# Regents Cloak Shielded Wallet — Privacy & Security Model

This document states exactly what Cloak's Shielded Wallet (`CLOAK_SHIELDED_WALLET_DEV`) protects, what it relies on, what it **does not** protect against, and what has vs. has not been verified live.

---

## 1. Cryptographic Engine & Audit Posture

- **Protocol:** RAILGUN v2 shielded pool (Groth16 proofs over BN254) on Ethereum mainnet (`0xFA7093CDD9EE6932B4eb2c9e1cde7CE00B1FA4b9`), Sepolia (`0xeCFCf3b4eC647c4Ca6D49108b311b7a7C9543fea`), and local Anvil test chains.
- **Rust client engine:** Built on [`ethereum/kohaku-rs`](https://github.com/ethereum/kohaku-rs) pinned to commit `a1936eb6dfe7ec505f9c939a2a789da79883ac12` (`kohaku-railgun`, `kohaku-railgun-poi`, `kohaku-railgun-sync`).
- **Audit honesty:** While the RAILGUN v2 smart contracts have public audits, **`kohaku-rs` and Cloak's `cloak-wallet` engine have not completed an independent third-party security audit.** The Shielded Wallet remains gated behind `CLOAK_SHIELDED_WALLET_DEV` (`Cloak Dev.app`) and is completely stripped from production `Cloak.app` builds (`-DDARKBLOOM`).

---

## 2. Network Isolation & Tor Transport

The `cloak-wallet` Rust helper runs inside a macOS `sandbox-exec` profile that denies all network access except:
1. A single ephemeral loopback TCP port hosting `ShieldedWalletTunnel`,
2. A single reserved loopback TCP port hosting the engine's in-process SHA-256-verified `ArtifactServer`, and
3. (Only on the local Test Chain) the specific loopback ports of local Anvil and the local Test Broadcaster.

### SecurityProfile Matrix
| Cloak Security Profile | Network Access | Tor Requirement | Clearnet Opt-In |
| --- | --- | --- | --- |
| **Local only** | Blocked (`offline`) | N/A — saved state stays readable offline | Impossible |
| **Anon only** | Allowed | **Locked ON** (`IsolateSOCKSAuth`, remote DNS) | Disabled & ignored |
| **All modes** | Allowed | **Default ON** | Explicit degraded toggle (`Direct · no Tor` amber pill) |

### Tor & HTTP Hardening Details
- **Dedicated Tor instance:** `ShieldedWalletTor` runs Cloak's bundled `Contents/Resources/tor/tor` on an owner-only data directory (`Shielded Wallet/tor`, `0o700`) with a Unix-domain `SocksPort` (`IsolateSOCKSAuth`) — never listening on TCP and never sharing state with Supervisor's VM Tor process.
- **Remote DNS & Circuit Isolation:** `ShieldedWalletTunnel` performs RFC 1928 + RFC 1929 SOCKS5 handshakes with `ATYP = 0x03` (`DOMAINNAME` — Tor exit resolves DNS; zero local DNS leaks) and unique per-connection/per-operation CSPRNG credentials incorporating the Rust engine's `Proxy-Authorization: Basic` operation scope (`sync`, `rpc`, `broadcast`, `artifact`).
- **Fail-closed:** If Tor is missing, fails to bootstrap, or rejects SOCKS5 auth, the tunnel returns `502 Bad Gateway` and **never falls back to clearnet**.
- **Strict Host Allowlist:** Only fixed protocol endpoints (`rail-squid.squids.live`, `ppoi.fdi.network`, `raw.githubusercontent.com`), user-configured HTTPS RPC hosts, and user-pinned HTTPS broadcaster/builder hosts may pass (`CONNECT host:443` only; everything else returns `403 Forbidden`).
- **TLS & HTTP Hygiene (`wallet/engine/src/http.rs`):** Every Rust `reqwest` client explicitly disables TLS session resumption (`rustls::client::Resumption::disabled()`), Referer headers, automatic redirects, and cross-operation idle connection pooling (`pool_max_idle_per_host(0)`).

### What Tor Does Not Solve
- Tor does **not** defend against a global passive adversary correlating timing/volume across Tor entry and exit nodes.
- Tor does **not** hide on-chain correlation if you deposit an unusual exact amount and immediately withdraw the same amount (amount/timing heuristics are addressed in Phase 2 anonymity guidance).

---

## 3. Gasless, Unlinkable Broadcasting

### `public_broadcaster` (Gasless Broadcaster)
- **Unlinkable gas:** The broadcaster pays ETH gas from its own relayer address; your wallet's public EOA requires **0 ETH** and never signs an on-chain transaction (`nonce == 0`).
- **Shielded fee inside ZK proof:** The broadcaster's fee is encoded as an additional shielded `AmountIntents::transfer` output to the broadcaster's pinned `0zk` address inside the exact same RAILGUN Groth16 proof.
- **Fee pinning & Chainlink sanity check:** Both `quote` and `send` enforce `feeAmount <= maxFeeCap` and query on-chain Chainlink `AggregatorV3Interface` feeds (`ETH/USD` + `USDC/USD`, checking round completeness, non-zero positive answer, and freshness) to reject abusive fees (> 3.0× fair on-chain gas ceiling) before proving.
- **Zero double-payment on retry:** Before network submission, the engine writes an encrypted, opaque HMAC-keyed `RecoveryRow` (recording the proof's tree and input nullifiers) into the v2 `.state2` file. On retry through an alternate broadcaster, the engine checks on-chain `RailgunSmartWallet.nullifiers(tree, nf)` first and enforces `require_shared_nullifier` so RAILGUN's on-chain nullifier set guarantees mutual exclusion: even if a hung primary broadcaster later broadcasts, at most **one** transaction can ever be mined.

### `relay_adapt_7702` (Sponsored EIP-7702 — Experimental)
- Generates a fresh, zero-ETH ephemeral EOA (`PrivateKeySigner::random()`), computes `adaptParams` committing to `(maxCoinbaseTip, maxFeePerGas, ephemeralAddress)`, binds `(relayAdapt7702Contract, adaptParams)` inside the RAILGUN ZK proof, signs an EIP-7702 Type-4 (`0x04`) transaction + `Authorization`, and submits `eth_sendRawTransaction` to a pinned builder RPC over an isolated Tor circuit.
- **Honest status:** Unit-tested and protocol-wired; **not yet dry-run on live Ethereum mainnet builders** (requires explicit mainnet approval and a deployed audited `RelayAdapt7702` contract).

### `self_eoa` (Self-Broadcast)
- Required for **Deposits (shields)** because funds originate from a public EOA.
- Available for sends/withdrawals as an explicit fallback with an amber warning (`EOA linked`): paying gas from your public EOA links that public address to the shielded transaction timestamp on-chain.

---

## 4. Proof of Innocence (POI) & Zero-Leak Proving Artifacts

### Range-Synced Local Merkle POI
- On Ethereum and Sepolia, Kohaku's `kohaku-railgun-poi` syncs PPOI Merkle tree leaves sequentially by range (`ppoi_poi_merkletree_leaves`), **never** querying per-note blinded commitments (`ppoi_pois_per_list` / `ppoi_merkle_proofs`).
- **Honest residual disclosure:** When spending notes, Kohaku still submits generated transact POI proofs (`ppoi_submit_transact_proof`) to the PPOI aggregator (`ppoi.fdi.network`). Cloak routes this submission over an isolated Tor circuit so your IP is not tied to the proof, but the aggregator still observes proof submission timing and public transaction hashes.

### Pre-Warmed SHA-256-Pinned Circuit Artifacts
- Downloading Groth16 proving keys on demand right before a send leaks your exact `(inputs x outputs)` circuit shape and spend timing to GitHub (`raw.githubusercontent.com`).
- `wallet/engine/src/artifacts.rs` embeds exact SHA-256 digests for all 33 `.br` files across 11 core RAILGUN & POI circuits (`01x01`–`03x03`, `poi/03x03`, `poi/13x13`) pinned to commit `98e6a5255ae4a12bcc1fdaa8ba3bfcf2e805166d`.
- Users can pre-warm all core circuits once over Tor (`Pre-warm` / `op: "prewarm"`). Every cached file is stored owner-only (`0o700`/`0o600`), SHA-256-verified on write AND on every read, and served to `Groth16Prover` via `RailgunBuilder::with_artifact_base_url` pointing to Cloak's loopback `ArtifactServer` — **zero outbound artifact fetches during proving** when pre-warmed (and optional strict `requirePrewarmedArtifacts` refuses uncached shapes outright).

---

## 5. On-Device & RPC Hardening

- **Multi-RPC Quorum:** When a user configures 2 or more independent HTTPS RPCs, `QuorumRpc` requires agreement across at least 2 endpoints for `eth_chainId`, `eth_blockNumber`, `eth_getBalance`, and required contract calls (Chainlink oracles, RAILGUN pool fees, balances). Disagreements fail closed.
- **Strict EIP-55 Checksums:** Both Rust (`action.rs`) and Swift (`ShieldedEIP55` pure-Swift Keccak-256) strictly reject mixed-case Ethereum addresses with invalid EIP-55 capitalization.
- **Touch ID / Owner Confirmation:** Private sends, withdrawals, and recovery-phrase reveals require macOS owner authentication (`LAContext` `.deviceOwnerAuthentication`).
- **Clipboard Hygiene (`ShieldedWalletClipboard`):** Copied recovery phrases are marked `org.nspasteboard.TransientType` + `org.nspasteboard.ConcealedType`, auto-clear after 30 seconds only if `NSPasteboard.changeCount` is unchanged (never wiping unrelated user copies), and wipe immediately on window close, session lock, or macOS sleep.
- **Encrypted Opaque Local State (`state.rs`):** Wallet directories are `0o700` and state files are `0o600`, encrypted with AES-256-GCM v2 (`CSW2`) with explicit AAD binding `chainID`, `instance`, and filename tag. Filenames use opaque HMAC-SHA256 tags (`<tag>.state2` / `tc-<tag>.state2`) rather than plaintext wallet IDs; legacy v1 `.state` files migrate cleanly on next save.

---

## 6. Formal Verification (`formal/`)

Two bounded Everystate TLA+ specifications verify critical state transitions (with planted-bug counterexample configs and JSONL conformance traces):
- `formal/models/ShieldedWallet.tla` — single-use quote binding, live pool fee recheck, full `eth_simulateV1` verification, view-only/offline gates, pending-op discard on failure, and liveness.
- `formal/models/ShieldedWalletBroadcast.tla` — `NoDoublePaymentOnBroadcasterRetry`, `BroadcasterFeeCapRespected`, `NoClearnetLeakUnderTorPolicy`, `NoUnverifiedArtifactInProver`, and liveness `BroadcastAttemptEventuallyResolves`.

*Scope honesty:* Bounded TLA+ checks verify stated invariants inside the modeled bounds during CI/review. They are not run inside the desktop app at runtime and do not prove the full Rust/Swift implementation bug-free or replace an audit.

---

## 7. Proven vs. Not Yet Proven

| Capability | Verification Status |
| --- | --- |
| Zero-ETH gasless `public_broadcaster` private send & withdrawal (`EOA nonce == 0`, broadcaster receives exact shielded fee note) | **Proven end-to-end** on local Anvil testchain (`wallet.rs`) |
| Chainlink `AggregatorV3Interface` abusive-fee refusal & `maxFeeCap` enforcement | **Proven end-to-end** on local Anvil mock Chainlink feeds |
| Alternate-broadcaster retry shared-nullifier double-payment guard & encrypted `RecoveryRow` persistence across restart | **Proven end-to-end** on local Anvil testchain + formally in `ShieldedWalletBroadcast.tla` |
| Multi-RPC quorum agreement & mismatch fail-closed | **Proven end-to-end** against honest & lying local RPC proxies |
| SHA-256 circuit artifact tamper rejection & loopback serving | **Proven** in Rust unit & integration tests + `ShieldedWalletBroadcast.tla` |
| Tor SOCKS5 (`ATYP=0x03`, per-op `IsolateSOCKSAuth`, `403` allowlist, `502` fail-closed zero clearnet fallback) | **Proven** against local Unix-socket mock SOCKS5 server (`ShieldedWalletPhase1Tests.swift`) |
| 30s `changeCount`-guarded clipboard auto-clear, pure-Swift EIP-55 Keccak-256, `SecurityProfile` transport matrix | **Proven** in `ShieldedWalletPhase1Tests.swift` |
| Opaque v2 AEAD (`CSW2`) state encryption, `0o700`/`0o600` permissions, flipped-byte rejection | **Proven** in Rust unit & testchain integration tests |
| Live Ethereum mainnet `public_broadcaster` / `relay_adapt_7702` spend with real funds | **NOT proven yet** — awaiting explicit mainnet dry-run authorization |
| Independent third-party security audit of `kohaku-rs` & `cloak-wallet` | **NOT completed** |
