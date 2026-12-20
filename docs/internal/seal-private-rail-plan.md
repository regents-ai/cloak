# Native SEAL Private Rail Architecture Plan (macOS-First, Dev-Gated, Sepolia Only)

- **Status:** Track 1 Phase 0 Source-Verified Architecture Spec (`feat/seal-private-rail`)
- **Upstream Reference:** `Polylog-Labs/seal-mono-repo` (MIT / Apache-2.0) @ `01ff3bc3d1bb0b50d1f65e694bd4574c9dfa8def`
- **Target Platform:** macOS-first (native Swift 6 / SwiftUI + Rust `cloak-core` / `cloak-ffi`). Windows and Linux are intentionally untouched in this wave.
- **Compile-Time Gate:** Rust `--features dev-private-funds` + Swift `-DCLOAK_DEV_PRIVATE_FUNDS`. Zero runtime environment-variable unlock; strictly excluded from production `Cloak.app` and release `libcloak_ffi.a`.

---

## 1. Upstream Protocol Reality (Historical Phase 0 snapshot, superseded by Section 8)

Inspected directly from `Polylog-Labs/seal-mono-repo`:

1. **Hash-Based Post-Quantum Proof Stack (`SPEC.md`, `SECURITY.md`, `crates/seal-client/`):**
   - Direct transact & consolidate verifiers use P100T (KoalaBear AIRs + Poseidon1 + FRI); batch settlement uses a 16-slot P100_BATCH tree (`RootVerifierTransact16P100`: `NUM_QUERIES=20`, `POW_BITS=24`).
   - `seal-stark` places every allocation >= 16 MiB into unlinked scratch files; upstream measured **0.69 GB (16 slots) – 0.72 GB (8 slots)** peak process footprint on a 16 GiB Apple M2 Pro at 4 workers (`SECURITY.md` lines 31–34). Cloak therefore enforces a conservative **750 MiB (`786,432,000` bytes)** `MemoryGovernor` headroom check and unloads active local LLMs before proving.
2. **Canonical Sepolia Testnet Deployment (`config/sepolia/testnet-config.json`, `deployment-receipts.json`, `relayer-pins.json`):**
   - `deploymentId`: `sepolia-0x0b81b27c1f6be9e38e3c26a1704733a8605525d3`
   - `chainId`: `11155111` (Ethereum Sepolia), `deploymentBlock` / `fromBlock`: `12315535`, checkpoint block hash `0xf822f6a608fd7e804201528418f5b7b5178280de0eba96717d84b158dd405655`.
   - Core pinned contracts:
     - `SealPool`: `0x0B81B27C1F6Be9e38e3c26a1704733a8605525d3` (codeHash `0xf9dab45b...`)
     - `SepoliaAaveV3`: `0xA10eBA9A7E2eB4Bd454617FEeE9857888891Fb18`
     - `Poseidon1KB16`: `0x5b3d19183AEA7d6E5843f15c69FA817EEC54EF61`
     - `TransactVerifierP100T`: `0x390BE24Ca4DC115E805eB6b399a3a73Ec7557041`
     - `ConsolidateVerifierP100T`: `0xB73042B36D5892e2d92120c6340D5AEC51c437E7`
     - `RootVerifierTransact16P100`: `0xF0094943c23db4f8c9ab236bc3b061CfFe3C3ADD`
     - `BatchSettlement`: `0xCcB7D6873307f22f877D55051D8702185d7aD9Dd`
     - `IntentAdapter`: `0x94f783B3f52f0061f80261EA22e10F72e6Ed427A`
     - `RfqAdapter`: `0x6CB08b1073CabEBFfE12304979f18526a064e846`
     - `DepositAdapter`: `0xdEaBFF0ad37F3d55458A6521fC5acF9EB6198276`
     - `ConvertAdapter`: `0xF88f5b2e38c21D0D5163254e75D17eD250E6D28A`
     - `SealRouteSolver`: `0x8545fb30d6994286Dd2bBD67A6597bf28deE9E8F`
   - 9 registered positions (`id = token | mode << 160`, `mode=0` idle, `mode=1` `aave`):
     - `ETH` (idle, 18 dec), `USDC` (idle + Aave V3, 6 dec), `USDT` (idle + Aave V3, 6 dec), `DAI` (idle + Aave V3, 18 dec), `WBTC` (idle + Aave V3, 8 dec).
   - Mainnet status (`config/ethereum/README.md`): Ethereum mainnet deployment has **not** yet been published (needs receipts, manager Safe, launch positions, public RPC, relayer endpoint, and runtime pins).
3. **`seal` (`seal-cli`) Wire Contract & Custody Model (`seal-cli/src/`):**
   - JSON envelope (`--json`): `{"schemaVersion":1,"ok":true,"data":...}` or `{"schemaVersion":1,"ok":false,"error":{"code","message"}}`.
   - Wallet DB (`--db`): AES-256-GCM under `HKDF-SHA256(signing_key, "seal.cli.wallet", "wallet|<chainId>|<pool>")`, AAD `"seal-cli-wallet|hash-based|<chainId>|<pool>"`, `format: "seal-cli-wallet"`, `stack: "hash-based"`.
   - Portable account backup (`seal account export FILE`): AES-256-GCM under the 24 words' vault key `K("seal.root|vault")`, AAD `"seal-account|hash-based"`, `format: "seal-account"`, `stack: "hash-based"` — interoperable with upstream web/CLI wallets.
   - SEAL Address format (`SPEC §4.13`, `seal-cli/src/address.rs`, `docs/public/spec/seal-address-vectors.json`):
     - Exactly **1,758 characters**: `SEAL_` prefix + 1,752 base-52 (`A–Z`, `a–z`) letters (175 × 10-letter blocks of 7 bytes + 1 × 2-letter block of 1 byte = 1,226 bytes) + 1 Luhn mod 52 check letter.
     - Decoded 1,226 bytes: suite `0x02` (1 B) ‖ `pk` (32 B, 8 canonical KoalaBear u32 `< 0x7f000001`) ‖ packed X-Wing viewing key (1,189 B: three 375-byte radix-3329 polynomials + 64 B `ρ ‖ X25519`) ‖ 4-byte `keccak256("SEAL address" ‖ bytes[0..1222])[0..4]`.
   - Safe two-step default: state-changing `seal-cli` commands (`deposit`, `withdraw`, `convert`, `consolidate`, `payment send`, `payment claim`, `payment reclaim`, `intent create`, `intent cancel`) return a `{"action":...,"execute":false,"review":...}` review payload unless `--execute` is explicitly supplied.

---

## 2. Exact Cloak Integration Architecture

```text
+-----------------------------------------------------------------------------+
|  RegentsCloak (macOS Swift 6 · #if CLOAK_DEV_PRIVATE_FUNDS)                 |
|  Private Funds Sidebar/Overview -> SealWorkspaceView -> SealSession         |
|  - Touch ID gate (OwnerAuth bypassGrace: true)                              |
|  - PrivateFundsLifecycle teardown adapter ("seal", all 14 triggers)         |
|  - SingleFlightTorLauncher (isolated Tor SOCKS5 circuit, zero clearnet)     |
|  - Native EVM signer deposit bridge (Sepolia 11155111, zero browser wallet) |
|  - Unloads local LLM models (Launch.supervisor.unloadLocalModels())         |
+-------------------------------------+---------------------------------------+
                                      |
             CloakFFI (C-ABI)         |        CloakChat (SealRailCore.swift)
             #[cfg(feature =          |        - SHA-256 binary verifier
               "dev-private-funds")]  |        - sandbox-exec supervisor
                                      v        - <= 1 MiB stdout/stderr cap
+-----------------------------------------------------------------------------+
|  cloak-core::seal (Deep Rust Domain & Policy Module)                        |
|  - Compile-time Mainnet lock (CLOAK_SEAL_MAINNET_AUDITED, no env override)  |
|  - Pinned Sepolia config + relayer-pins.json codeHash validator             |
|  - Exact SPEC §4.13 SEAL_ address validator (Luhn-52 + keccak + KoalaBear)  |
|  - Fail-closed SecurityProfile / Offline / Tor / HTTPS allowlist / SSRF     |
|  - Arg-array-only seal-cli command builder (zero shell interpolation)       |
|  - Strict schemaVersion:1 --json envelope parser + secret redaction         |
|  - O_NOFOLLOW + 0600 atomic encrypted backup writer & symlink guard         |
|  - macOS Seatbelt profile generator + MemoryGovernor 750 MiB headroom check |
+-------------------------------------+---------------------------------------+
                                      |
                    /usr/bin/sandbox-exec -p <profile> <pinned-seal-bin>
                    (deny network*, allow ONLY isolated Tor socket + workDir)
                                      v
+-----------------------------------------------------------------------------+
|  Confined native `seal` (`seal-cli`) Worker Subprocess                      |
|  - Verified against SHA-256 pin before exec (O_NOFOLLOW, non-world-writable)|
|  - Owner-only 0700 workDir + tmp/ (for seal-stark 16 MiB unlinked scratch)  |
|  - Isolated AES-256-GCM wallet DB (`seal-wallet.json`, 0600)                |
|  - Zero key material passed on argv; ephemeral keyfile in 0700 dir zeroized |
+-----------------------------------------------------------------------------+
```

### Deep Module & Seam Placement
- **`core/crates/cloak-core/src/seal.rs`** (external seam behind `cloak-ffi`): concentrates all protocol invariants, Sepolia config/codeHash pins, `SEAL_...` SPEC §4.13 validation, network/Tor/SSRF/Offline policy enforcement, arg-array `seal-cli` command planning, schema-v1 JSON parsing + secret redaction, Seatbelt policy generation, `MemoryGovernor` headroom checks, and `O_NOFOLLOW` `0600` atomic backup file writes in a single deep Rust module.
- **`core/crates/cloak-ffi/src/dispatch.rs`** (`dispatch_seal` under `#[cfg(feature = "dev-private-funds")]`): exposes 6 compact ops (`seal.registry`, `seal.validate_address`, `seal.validate_config`, `seal.plan_command`, `seal.parse_envelope`, `seal.write_backup`), honoring `effective_science_policy` so synced `LocalOnly` / `offlineSessionEnforced` always fail closed.
- **`app/Sources/CloakChat/SealRailCore.swift`** (`#if CLOAK_DEV_PRIVATE_FUNDS`): holds Swift value DTOs, Sepolia deposit bridge intent planning, binary SHA-256 pin verification, and `sandbox-exec` process execution (cleanly testable by `CloakTests`).
- **`app/Sources/RegentsCloak/SealSession.swift` & `SealWorkspaceView.swift`** (`#if CLOAK_DEV_PRIVATE_FUNDS`): `@MainActor @Observable` session store with monotonic run IDs, `PrivateFundsLifecycle` adapter registration, Touch ID gating, and native macOS grouped-`Form` UI.

---

## 3. Mandatory Honest Maturity & Custody Boundaries (Spec + UI)

Every surface (spec, Rust constants, SwiftUI banner, review sheets, and backup card) enforces and displays these three non-negotiable disclosures:

1. **Sepolia Testnet ONLY (Compile-Time Mainnet Lock):**
   - Ethereum Mainnet (`chainId == 1`) and every chain other than Sepolia (`11155111`) are **hard-blocked fail-closed** (`seal_mainnet_blocked` / `seal_unsupported_chain`).
   - There is **no runtime environment variable** to unlock mainnet; unlocking requires a future compile-time flag (`CLOAK_SEAL_MAINNET_AUDITED`) strictly after upstream SEAL deploys audited mainnet contracts and closes its `SECURITY.md` release obligations:
     - circuit production sign-off & AIR/generated-verifier refinement,
     - independent review of X-Wing payment memos & relay envelopes, and
     - full joint ZK transcript simulation of salted commitments, openings, and adaptive Fiat–Shamir challenges.
   - Keep Sepolia balances testnet-only; never assume production audit posture.
2. **Mandatory Encrypted Backup Export (`account export`, `0600` Atomic `O_NOFOLLOW` + Touch ID):**
   - Explicitly warns users that **24 recovery words alone do NOT recover**:
     - incoming peer payments (reclaimable or final/direct memos not backed up elsewhere),
     - off-chain RFQ legs & handed-out precommitments,
     - pending outgoing payments you may want to reclaim after 7 days, or
     - open intents / proofs not yet on-chain.
   - Cloak gates backup export behind Touch ID (`OwnerAuth`, `bypassGrace: true`), validates output paths fail-closed against symlinks (`O_NOFOLLOW`) and world-writable parent directories, and writes atomically with `0600` owner-only permissions.
   - Tracks `backupState` (`requiredBeforeDeposits` / `exported(timestamp, sha256Prefix)` / `staleAfterActivity`) and surfaces a persistent warning whenever an account has no verified export or has unbacked-up RFQ/payment activity.
3. **Honest Privacy & Visibility Disclosures (No ASP / No Protocol Viewing Keys):**
   - SEAL uses **zero Association Set Providers (ASPs)** and **zero protocol-level viewing keys**.
   - However, **public deposits, public withdrawals, on-chain settlement timing, selected relayer action payloads, and RFQ maker leg details (pair, rounded size, and accepted taker proof)** remain visible to those parties (`SECURITY.md` lines 5–7; `docs/guides/SWAP.md` line 90).
   - Cloak never routes SEAL RPC or relayer traffic over clearnet when `LocalOnly` or `Offline` is active, and defaults strictly to isolated Tor SOCKS5 with redirects disabled and SSRF/non-allowlist hosts blocked.

---

## 4. Funding SEAL Deposits via Cloak's Native EVM Signer

SEAL's `seal-cli` separates **account privacy keys** (derived solely from the 24 recovery words) from the **Ethereum transaction signer** (`--key-file`), which signs ERC-20 `approve` + `SealPool.deposit(token, amount, pre, mode, hint)` and pays Sepolia ETH gas.

Cloak reuses its existing native macOS Keychain-sealed secp256k1 EVM signer architecture (same device-only `kSecAttrAccessibleWhenUnlockedThisDeviceOnly` custody model as `PrivateWalletDepositBridge.swift`, with **zero** `mkcert`, **zero** `/etc/hosts`, **zero** local web server, and **zero** browser wallet extension):

1. User selects a registered Sepolia position (`ETH` idle or `USDC`/`USDT`/`DAI`/`WBTC` idle or `:aave`) and amount in Cloak's SEAL workspace.
2. Step 1 (Review — dry run): Cloak invokes `seal --json deposit <POS> <AMOUNT>` (without `--execute`) to fetch `previewDeposit` shares & `minShares` over isolated Tor and presents a clear review disclosing that **deposits are public on-chain on Sepolia**.
3. Step 2 (Touch ID + Scoped Execution): After Touch ID (`OwnerAuth.authenticateForSigning(..., bypassGrace: true)`), Cloak checks `MemoryGovernor` headroom (unloading local LLMs if needed), materializes an ephemeral `0600` signer key file inside the `0700` `sandbox-exec` work directory (zeroized and unlinked in `defer`), executes `seal --json deposit <POS> <AMOUNT> --min-shares <MIN> --execute` inside `sandbox-exec`, and immediately wipes the ephemeral key file on completion/cancellation.
4. No files owned by Track 2 (`wallet/engine/src/hardware.rs`, `wallet/lean-interop/src/clear_sign.rs`) are touched.

---

## 5. Production Exclusion & LOC Budget Plan

### Zero-Leak Production Exclusion
- Rust: all SEAL code is gated behind `#[cfg(feature = "dev-private-funds")]`. A dedicated integration test `core/crates/cloak-ffi/tests/seal_gate.rs` verifies that default (prod) builds reject every `seal.*` op with `unknown_op` and omit `"seal"` from `providers.integration_catalog`.
- Build & Bundle Audits:
  - `scripts/build_cloak_ffi.sh`: adds SEAL-specific symbol patterns (`seal_pool|seal_rail|SealPool|cloak_seal_helper|seal_cli_wallet|seal_address`) to `FORBIDDEN_RE` when `--dev-private-funds` is absent.
  - `scripts/verify_prod_exclusion.py`: adds `"seal"`, `"cloak-seal-helper"`, `"seal-cli"` to `FORBIDDEN_FILENAME_EXACT`, SEAL path substrings to `FORBIDDEN_PATH_SUBSTRINGS`, and SEAL preview byte markers to `FORBIDDEN_PREVIEW_BYTES_RE`.

### LOC Budget Plan vs `scripts/check_budgets.py`
Baseline on `origin/main @ 9393eabc`: `297,739 / 299,000` prod LOC (`+1,261` headroom). Track 1 ceiling: **<= 600 net prod LOC** (target ~520–560 prod LOC; never modify `MAX_PROD_LOC`).

| File | Prod LOC Target | Budget Bucket |
|---|---:|---|
| `core/crates/cloak-core/src/seal.rs` (excluding `#[cfg(test)]`) | ~230 | Prod (dev-gated) |
| `core/crates/cloak-core/src/lib.rs` + `provider_registry.rs` | ~14 | Prod (dev-gated) |
| `core/crates/cloak-ffi/src/dispatch.rs` | ~32 | Prod (dev-gated) |
| `app/Sources/CloakChat/SealRailCore.swift` | ~95 | Prod (dev-gated) |
| `app/Sources/RegentsCloak/SealSession.swift` | ~85 | Prod (dev-gated) |
| `app/Sources/RegentsCloak/SealWorkspaceView.swift` | ~95 | Prod (dev-gated) |
| `PrivateFundsLifecycle.swift` + `ShieldedWalletView.swift` + `SettingsChrome.swift` | ~23 | Prod (dev-gated) |
| **Estimated Net Prod LOC Delta** | **~574 (<= 600)** | **Within budget** |
| `docs/internal/seal-private-rail-plan.md`, `scripts/*`, Rust tests, `app/Tests/*`, `app/Sources/RegentsCloak/Dev/*` | Uncapped | `0` prod LOC |

---

## 6. Phase 2 Architecture — Deep Rust Confined Executor, Unmodified `seal-cli` Tor RPC Bridge & Full Wallet Lifecycle

### Source-Verified Upstream Findings Driving Phase 2
Direct inspection of `Polylog-Labs/seal-mono-repo` (`seal-cli/Cargo.toml`, `seal-cli/src/cli.rs`, `seal-cli/src/rpc.rs`, `seal-cli/src/ops.rs`, `seal-cli/src/chain.rs`) uncovered four critical requirements that Phase 2 resolves cleanly:

1. **Upstream `seal-cli` ignores SOCKS5 & system proxy env vars:** `seal-cli/Cargo.toml` compiles `reqwest = { version = "0.12", default-features = false, features = ["json", "rustls-tls"] }` (neither `socks` nor `system-proxy` is enabled). Passing `HTTPS_PROXY=socks5h://...` is silently ignored by an unmodified upstream `seal` binary, and `rpc.rs:181` strictly accepts `http` or `https` for `--rpc-url`.
   - **Phase 2 Fix:** Move execution into a deep Rust module (`core/crates/cloak-core/src/seal_exec.rs`, strictly `#[cfg(feature = "dev-private-funds")]`) that starts a **per-run authenticated loopback JSON-RPC reverse proxy (`http://127.0.0.1:<ephemeralPort>/<64-hex-token>`)**.
   - Seatbelt confines `seal` strictly to `(deny network*)(allow network-outbound (remote tcp "localhost:<ephemeralPort>"))` + `(deny file-write*)(allow file-write* (literal "/dev/null"))(allow file-write* (subpath "<canonWorkDir>"))`.
   - Cloak's Rust host validates the constant-time 256-bit path bearer token, strictly allowlists only the 9 Ethereum JSON-RPC methods `seal-cli` uses (`eth_chainId`, `eth_getBlockByNumber`, `eth_getLogs`, `eth_call`, `eth_estimateGas`, `eth_getTransactionCount`, `eth_gasPrice`, `eth_sendRawTransaction`, `eth_getTransactionReceipt`), caps request (`1 MiB`) and response (`4 MiB`) payloads, and forwards exclusively over Cloak's `TorSocksResolver` isolated Tor circuit (`redirect::Policy::none()`, pinned Sepolia HTTPS allowlist, `LocalOnly` / `Offline` fail-closed).
   - **Result:** An **unmodified** upstream `Polylog-Labs/seal-mono-repo` `seal` binary runs 100% over Cloak's isolated Tor with zero DNS leaks and zero clearnet fallback.
2. **Upstream `seal account export` calls `eth_chainId` (`cli.rs:513`):** Running `seal account export` with `deny network*` fails `o.chain.check_chain().await?`.
   - **Phase 2 Fix:** For `AccountExport`, Cloak's loopback RPC bridge enters **`OfflineChainIdOnly` mode**: it answers ONLY `eth_chainId` with `"0xaa36a7"` (Sepolia `11155111`) locally in memory and rejects every other RPC method with HTTP `403`, achieving **100% zero-network offline backup exports** even when `LocalOnly` or `Strict Offline Session` is active!
3. **TOCTOU binary swap & missing `testnet-config.json` / ephemeral keyfile lifecycle:**
   - Phase 2 re-verifies the pinned `seal` binary's SHA-256 via `O_RDONLY | O_NOFOLLOW` + `fstat` (regular, executable, non-world-writable, `<= 256 MiB`) right before EVERY execution.
   - Materializes the canonical pinned Sepolia `testnet-config.json` (21 pinned `codeHashes`, 9 positions, checkpoint `12315535`, `chainId 11155111`) atomically (`0600` + `O_NOFOLLOW`) inside `0700` `workDir`.
   - Provisions a dedicated device-only macOS Keychain secp256k1 signer (`SealWalletKeychain`, `sh.regents.cloak.seal-sepolia-wallet`) and materializes its hex key into `<workDir>/.cloak-seal-ephem-<uuid>` (`0600` + `O_NOFOLLOW`) guarded by a Rust RAII `Drop` handle that overwrites the file with zeros (`sync_all`) and unlinks it on normal exit, error, or timeout.
4. **Upstream two-step minimums & unique payment output paths (`ops.rs:44`, `ops.rs:552`):**
   - `deposit`, `withdraw`, and `convert` require `--min-shares` / `--min-assets` when `--execute` is set (`seal_min_required` enforced fail-closed in `build_cli_invocation`).
   - `payment send` refuses an existing `--output` path; Cloak generates unique per-send output filenames (`payment-<uuid>.json`) inside `workDir`.

### Phase 2 FFI Ops (All `#[cfg(feature = "dev-private-funds")]`, Zero Prod Leaks)
- Existing 6 ops preserved: `seal.registry`, `seal.validate_address`, `seal.validate_config`, `seal.plan_command`, `seal.parse_envelope`, `seal.write_backup`.
- New 3 ops added under `dispatch_seal` (and audited in `seal_gate.rs` + `SealPrivateRailTests.swift`):
  - `seal.verify_binary`: `O_NOFOLLOW` SHA-256 + mode/size verification returning `SealVerifiedBinary`.
  - `seal.verify_backup`: `O_NOFOLLOW` read + 4-key `seal-account` AES-256-GCM validation returning `SealBackupReceipt`.
  - `seal.execute`: full confined execution (binary re-verify, `0700` `workDir`, pinned `testnet-config.json`, RAII `0600` ephemeral keyfile, loopback Tor/offline JSON-RPC bridge, macOS `/usr/bin/sandbox-exec`, bounded 1 MiB stdout drain + SIGKILL timeout, envelope parse + secret redaction, atomic `0600` backup save for `AccountExport`, one-time `words_out` zeroize-and-read for `AccountNew`).

### Phase 2 Net Production LOC Plan (`<= 0` Net Delta on `origin/main @ 54e698d4`)
Consolidating `SealTorLoopbackBridge` (`-99` LOC), `SealSandboxedRunner` (`-272` LOC), and duplicated `SealSession` FFI wrappers (`~-150` LOC) out of Swift into the single deep Rust `seal_exec.rs` module keeps Phase 2 at **`<= 0` net prod LOC** (strictly within `<= 306,000` with `rustfmt --edition 2024` and idiomatic multi-line Swift).

---

## 7. Phase 3 Architecture — Upstream `64827ac` Sync, State-Machine Hardening, Human-Unit UI & Dev-Gated Agent Home MCP

### Upstream Tracking (`Polylog-Labs/seal-mono-repo @ 64827ac5d7a8d528ac2e086a8aa31c9701b52cda`)
- `scripts/build_seal_dev_runtime.sh` pins upstream `64827ac5d7a8d528ac2e086a8aa31c9701b52cda` (Sepolia `testnet-config.json` pins unchanged; Ethereum mainnet remains unreleased / compile-locked off).
- `scripts/check_seal_upstream.py` deterministically audits `PINNED_COMMIT` and Sepolia pool/RFQ/block pins against a local `Polylog-Labs/seal-mono-repo` checkout.
- Added upstream `64827ac` CLI flows:
  - `SealAction::PaymentImport` (`seal payment import <file>`, leveraging upstream's X-Wing encrypted memo verification against chain, pool, position, shares, blind/pending opening, and precommitment; staged via `O_NOFOLLOW` + JSON validation + zeroized ephemeral temp file).
  - `SealAction::Consolidate` (`seal consolidate <position> [--execute]`, backed by upstream's Lean 4 `ConsolidateSettlement` proofs, Touch ID gated on `--execute`).

### State-Machine Audit Fixes (#1–#9)
1. **Mid-call revocation & wallet DB serialization:** Added `seal.cancel` FFI op, `models.sync_policy` live revocation hook (`cancel_active_executions(network_only: true)` when `LocalOnly` or `offline_session_enforced` activates), per-`work_dir` `tokio::sync::Mutex` serializing `seal-wallet.json`, cancellation selection in both `run_sandboxed_process` and `SealLoopbackRpcBridge`, and explicit `SealWorkerPhase` (`idle | running(epoch) | cancelling`) in Swift.
2. **Touch ID & `NSSavePanel` TOCTOU:** `SealSession.runConfined` re-evaluates `networkPosture` and `teardownEpoch` *after* `OwnerAuth.authenticateForSigning`; `exportEncryptedBackup` opens `NSSavePanel` before Touch ID.
3. **Live `MemoryGovernor` `.prover` lease:** `SealSession.runConfined` acquires/releases `WorkLeaseKind.prover` (`786_432_000` B, `explicitCompute`, `nonPreemptible`) and passes live `activeGovernorBytes` into `seal.registry` and `seal.execute`.
4. **Persisted `backupState` & clean account resets:** Non-secret backup state metadata persists in `UserDefaults`; `createSealAccount` / `importFromRecoveryWords` / `importEncryptedBackup` clear prior account volatile fields and mark 24-word restores `.staleAfterActivity`.
5. **Async address-validation race guard:** `validateRecipientAddress()` re-checks `sendRecipient == trimmed` after `await`.
6. **Post-broadcast error backup tracking:** `SealLoopbackRpcBridge` tracks `broadcast_attempted` on `eth_sendRawTransaction` and surfaces `seal_post_broadcast_error` so interrupted broadcasts always mark `backupState` stale.
7. **Bound quotes, `depositIntent` clearing & static `"seal"` lifecycle adapter:** `SealBoundQuote` verifies input-tuple parity and 120s TTL on `--execute`; editing deposit inputs clears `depositIntent`; `"seal"` registers statically in `PrivateFundsLifecycle.shared`.
8. **APFS zero-copy staging & orphan sweep:** `try_clonefile_nofollow` uses `CLONE_NOFOLLOW | CLONE_NOFOLLOW_ANY` (`0x0009`), `TempFileGuard::drop` handles dir-swap cleanup, and `sweep_stale_ephemeral_files` scrubs crashed `.cloak-seal-*` / `export-*` / `words-*` files older than 10 minutes.
9. **Dry-run payment cleanup:** Armed/disarmed `TempFileGuard` prevents dry-run or failed `PaymentSend` from leaking `state/payment-*.json`.

### Human-Unit UI, Privacy Shield & Dev-Gated Agent Home MCP
- **Human-Unit Decimal UI:** Exact arbitrary-precision `SealAmountFormatter.parseDecimalToAtomic` (zero floating-point rounding up to 18 decimals) lets users type normal amounts (`1.5` USDC, `0.05` ETH) while displaying exact base units and human-formatted balance rows.
- **Privacy Shield:** `RedactionMap` (`SHIELDED_ADDR`) masks 1,758-char `SEAL_...` stealth addresses reversibly across Cloak chat, `cloak scrub`, and Cloak Incognito.
- **Dev-Gated Agent Home MCP (`cloak-door`, `#[cfg(feature = "dev-private-funds")]` & local-only):** `cloak_seal_registry`, `cloak_seal_validate_address`, and `cloak_seal_draft_review` (Private Inbox drafts only, zero wallet/key access, blocked from Remote MCP Bridge, audited by `seal_mcp_gate.rs` and `scripts/verify_prod_exclusion.py`).

---

## 8. Upstream `88d78416` Sync (Sepolia Rotation & GPUI Unified Alignment)

The runtime pin moves from `64827ac5` to `88d78416b386df8015bc958e6c92d3acb9c9545c`.
All 24 files under `seal-cli/` are byte-identical. The 16-slot aggregate proof now uses 22 root queries
instead of 20. Sepolia rotated its verifiers, pool and adapters and now lists 12 positions, up from 9.

| Sepolia field | Current pin |
| --- | --- |
| `deploymentBlock` | `12354772` |
| `pool` | `0x94dCF8e3daf36Cc4521f87Cc1E2667c343990b93` |
| `rfqAdapter` | `0x076F79E208EeA1e8BBE79a82Af42bbdE3cC993cB` |
| `defaultRpcUrl` | `https://ethereum-sepolia.publicnode.com` |

`seal_exec.rs` uses `state/seal-wallet-<deploymentId>.json` for each deployment. It leaves
`state/seal-wallet.json` untouched. Recovery requires the matching prior config and runtime.
Notes do not migrate automatically.

`scripts/check_seal_upstream.py` resolves `origin/main` or `HEAD` once and reads that revision with
`git show <ref>:<path>`. It compares `reference/seal-sepolia-pins.v1.json` with `testnet-config.json`,
`relayer-pins.json`, `deployment-receipts.json`, the runtime pin and the constants in `seal.rs`.

At this revision, Ethereum mainnet remains unreleased and compile-locked off in Cloak.
Upstream `config/ethereum/` contains only `README.md`. Upstream `SECURITY.md` describes conditional
proof bounds and gives no numerical quantum forgery bound from the classical analysis.

`feat/gpui-seal` targets `origin/feat/gpui-unified`. The GPUI desktop reads `cloak_core::seal` constants
directly. This sync leaves legacy Swift references in `app/` untouched.
