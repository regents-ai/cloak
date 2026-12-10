# Regents Cloak Shielded Wallet — Privacy & Security Model

This document states exactly what Cloak's Shielded Wallet (`CLOAK_SHIELDED_WALLET_DEV`) protects, what it relies on, what it **does not** protect against, and what has vs. has not been verified live.

---

## 1. Cryptographic Engine & Audit Posture

- **Protocol:** RAILGUN v2 shielded pools (Groth16 proofs over BN254) on Ethereum (`1`: `0xFA7093CDD9EE6932B4eb2c9e1cde7CE00B1FA4b9`), Arbitrum (`42161`: `0xFA7093CDD9EE6932B4eb2c9e1cde7CE00B1FA4b9`), Polygon (`137`: `0x19b620929f97b7b990801496c3b361ca5def8c71`), Sepolia (`11155111`: `0xeCFCf3b4eC647c4Ca6D49108b311b7a7C9543fea`), and local Anvil test chains (`31337`), plus cross-chain swap/bridge destinations on Base (`8453`), Tempo (`4217`), and Arc (`5042`).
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
- **Strict Host Allowlist:** Only fixed protocol endpoints (`rail-squid.squids.live`, `ppoi.fdi.network`, `raw.githubusercontent.com`, `api.cow.fi`, `app.across.to`), user-configured HTTPS RPC hosts, and user-pinned HTTPS broadcaster/builder hosts may pass (`CONNECT host:443` only; everything else returns `403 Forbidden`).
- **TLS & HTTP Hygiene (`wallet/engine/src/http.rs`):** Every Rust `reqwest` client explicitly disables TLS session resumption (`rustls::client::Resumption::disabled()`), Referer headers, automatic redirects, and cross-operation idle connection pooling (`pool_max_idle_per_host(0)`).

### What Tor Does Not Solve
- Tor does **not** defend against a global passive adversary correlating timing/volume across Tor entry and exit nodes.
- Tor does **not** hide on-chain correlation if you deposit an unusual exact amount and immediately withdraw the same amount (amount/timing heuristics are addressed in Phase 2 anonymity guidance).

---

## 3. Gasless, Relayer-Funded Broadcasting

### `public_broadcaster` (Gasless Broadcaster)
- **Decoupled gas funding:** The broadcaster pays ETH gas from its own relayer address so your wallet's public EOA requires **0 ETH** and never signs an on-chain transaction (`nonce == 0`); timing and value correlation boundaries still apply.
- **Shielded fee inside ZK proof:** The broadcaster's fee is encoded as an additional shielded `AmountIntents::transfer` output to the broadcaster's pinned `0zk` address inside the exact same RAILGUN Groth16 proof.
- **Fee pinning & Chainlink sanity check:** Both `quote` and `send` enforce `feeAmount <= maxFeeCap` and query on-chain Chainlink `AggregatorV3Interface` feeds (`ETH/USD` + `USDC/USD`, checking round completeness, non-zero positive answer, and freshness) to reject abusive fees (> 3.0× fair on-chain gas ceiling) before proving.
- **Automatic Multi-Broadcaster Failover & Zero Double-Payment on Retry:** Before network submission, the engine writes an encrypted, opaque HMAC-keyed `RecoveryRow` (recording the proof's tree and input nullifiers) into the v2 `.state2` file. When fallback broadcasters (`fallbackBroadcasters: [{ url, railgunAddress }]`) are pinned and the primary broadcaster fails with a network or 5xx error, the engine automatically queries on-chain `RailgunSmartWallet.nullifiers(tree, nf)` first, then fails over to each pinned fallback broadcaster (reusing the proof when fee addresses match, or re-proving with `require_shared_nullifier` guaranteed when fee addresses differ) so RAILGUN's on-chain nullifier set enforces mutual exclusion: even if a hung primary broadcaster later mines, at most **one** transaction can ever confirm. Every pinned primary and fallback HTTPS host is explicitly allowlisted in `ShieldedWalletTunnel`.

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

## 6. Phase 2 Pool Intelligence, Note Visibility & Redacted Activity

- **Honest Live On-Chain Pool Anonymity Stats (`pool_stats`):** Actively scans real on-chain RAILGUN `RailgunSmartWallet::Shield` and `Unshield` logs via `eth_getLogs` across all participants in the rolling window (bucketing gross and net-of-protocol-fee denominations into `100 / 500 / 1000 / 5000 USDC` and `0.1 / 0.5 / 1 ETH`), cached inside encrypted `.state2` for instant offline viewing, always reporting `isDistinctDepositorEstimate = false` with an explicit non-depositor disclaimer.
- **Inline Non-Blocking Privacy Guidance (`ShieldedPrivacyHintsBanner`):** Flags unique or dust amounts, rapid deposit-to-exit round-trips, multi-note change splits, degraded direct-clearnet transport, and stale pool snapshots without blocking the user, offering optional one-click rounding to common pool buckets.
- **Real Per-UTXO Notes (`notes_and_utxos`):** Surfaces individual unspent and spent RAILGUN UTXO notes directly from Kohaku's Merkle indexer (real tree/leaf indices, real `0x...` blinded commitment prefixes, live Proof-of-Innocence standby status) alongside encrypted in-flight broadcast recovery rows (`inFlightBroadcast`).
- **Live Cryptographic Self-Audit (`privacy_audit` + "Verify Privacy…" Sheet):** Executes real-time on-device verification inside the sandboxed engine: inspects `.state2` `CSW2` AEAD header, `0o600`/`0o700` POSIX permissions, and opaque HMAC filename; actively re-hashes every cached pinned `.br` circuit file via SHA-256; queries live Chainlink `ETH/USD` and `USDC/USD` rounds and RPC quorum agreement; and verifies zero ephemeral address reuse or main-EOA collisions, outputting a zero-secret redacted proof receipt.
- **Encrypted Activity & Redacted-by-Default Export (`activity_history`):** Local transaction history is stored exclusively inside encrypted `.state2` (never uploaded). CSV/plain-text exports default to **Redacted** mode (shortened hashes/addresses, `0o600` atomic writes) and show an explicit warning if the user opts into unredacted export.

---

## 7. Phase 3 Multi-Chain, Verified Private Swaps & 1-Click Private AI Funding

### Verified Private Swaps & Real Protocol Execution (`real_rails.rs`, `private_swap_quote`, `private_swap_execute`)
- **Canonical Protocol Builders & Signers:**
  - **CoW Protocol GPv2 (`0x9008D19f58AAbD9eD0D60971565AA8510560ab41`, VaultRelayer `0xC92E8bdf79f0507f65a392b0ab4667716BFE0110`):** Exact EIP-712 `Gnosis Protocol` `v2` domain separator (verified byte-for-byte against Ethereum mainnet `0xc078f884a2676e1345748b1feace7b0abee5d00ecadb6e574dcdd109a63e8943` and `GPv2Order.TYPE_HASH` `0xd5a25ba2e97094ad7d83dc28a6572da797d6b3e7fc6663bd93efb789fc17e489`), signed strictly by a single-use ephemeral HD order signer (never the user's main EOA) and submitted to `api.cow.fi/{mainnet,arbitrum_one,base,sepolia}` over an isolated Tor circuit.
  - **Across v3 `SpokePool.depositV3` (`0x7b939232`) & RAILGUN `RelayAdapt` Multicall:** Verified EIP-55 SpokePool registry across Ethereum, Arbitrum, Polygon, Base, and Sepolia, exact `depositV3` ABI encoding, `RelayAdapt.multicall(true, [ERC20.approve, SpokePool.depositV3])` builder, and isolated-Tor `app.across.to/api/suggested-fees` quoting.
  - **Strict Mainnet Fail-Closed Execution Gate:** Live execution with pre-broadcast `eth_simulateV1` is enabled on Sepolia (`11155111`) and local testchain (`31337`), while mainnet networks (`1`, `42161`, `137`, `8453`) **fail closed** unless explicit `CLOAK_SHIELDED_MAINNET_EXECUTE=1` opt-in is set.
- **Fail-Closed Verification (Engine + macOS + Windows):** Before signing or broadcasting, both the Rust engine and client verifiers independently verify:
  1. On-chain Chainlink `AggregatorV3Interface` reference pricing (round completeness, positive answer, staleness <= heartbeat, future clock skew <= 120s, and oracle deviation ceiling <= 250 bps),
  2. Strict slippage floor (`minBuyAmount` <= `expectedBuyAmount` and within user `maxSlippageBps`),
  3. Canonical single-use quote digest (`exactQuoteSha256` over `\u{1F}`-delimited `cloak.private_swap_quote.v1` fields),
  4. Quote expiration and strict replay rejection against persisted encrypted `consumed_quote_hashes` in `.state2` (written before broadcast).

### 1-Click "Fund Private AI From Shielded Pool" & 2-Hop Provider Activation (`private_ai_fund_quote`, `private_ai_fund_execute`)
- **Supported Targets:** `zkapiEth` (zkAPI ETH), `veniceBaseUsdc` (Venice Base USDC), and `boundlessTempoUsdce` (Boundless Tempo USDC.e), gated by the active `SecurityProfile` (blocked under `Local only`; `Anon only` requires isolated Tor).
- **Monotonic One-Time HD Ephemeral Addresses & 2-Hop Activation:** Derived inside the Rust engine via domain-separated HMAC-SHA256 from a zeroized ephemeral root (`m/44'/60'/1984'/1'/<index>`), never retaining the BIP-39 mnemonic in RAM. Hop 1 gaslessly unshields `0zk -> fresh ephemeral HD address`; when an optional verified EIP-55 `destinationDepositAddress` (bound into `exactQuoteSha256`, strictly disjoint from main EOA & ephemeral hop) is supplied, Hop 2 re-derives the ephemeral signer in RAM, simulates with `eth_simulateV1`, and forwards the exact arrived balance to the provider deposit address while keeping the user's main public EOA at `nonce == 0`. If Hop 2 is omitted or deferred, funds remain safely recoverable via `sweep_ephemeral` back into `0zk`.
- **Stranded-Funds-Proof Ephemeral Vault Recovery (`ephemeral_vaults`, `sweep_ephemeral`):** Every funded one-time ephemeral AI address is tracked in encrypted `.state2` so live on-chain leftover balances can be inspected and swept strictly back into the user's own RAILGUN `0zk` shielded pool via deterministic HD re-derivation — **hard-forbidden from ever sweeping back to the user's main public EOA** (proven on Anvil with main EOA `nonce == 0` and formally in `ShieldedWalletPhase3SwapAndAIFund.tla` via `NoEphemeralSweepToMainEOA`).
- **Hard Unlinkability Guards:** Both engine and UI fail closed if a proposed funding or destination address has ever been used before, matches any known public EOA of the user, lacks a non-empty `isolatedTorCircuitId`, fails EIP-55 checksum validation, or fails canonical `exactQuoteSha256` (`cloak.private_ai_fund_quote.v1`) / Chainlink / slippage checks.
- **Honest Residual Risks:**
  - The destination deposit amount and timestamp are visible publicly on the destination chain (Ethereum, Base, or Tempo).
  - Funding immediately after shielding a matching amount weakens timing/amount unlinkability.
  - Cross-chain fills rely on Across/bridge relayer settlement honesty and liveness; unshielding directly to an ephemeral address still exposes the destination fill event on-chain.

---

## 7B. Phase 4B USB-Only Ledger & Trezor Hardware-Derived Custody (`hardware_devices`, `hardware_derive_wallet`)

> **Honest Custody Boundary (Hardware-Derived Software Custody — NOT On-Device `0zk` Signing):**
> Because RAILGUN Groth16 zero-knowledge proofs cannot yet execute inside Ledger or Trezor secure elements, Cloak uses your USB hardware wallet solely to sign a one-time, domain-separated EIP-191 personal-sign challenge (`Cloak Shielded Wallet Key Derivation v1`) over direct USB HID. Your hardware wallet's root seed phrase **never** leaves the device, and re-signing with the same USB device (even across Ledger models, e.g., Nano X → Stax) deterministically recovers the exact same RAILGUN `0zk` wallet via `HMAC-SHA256("cloak.shielded.hw.v1", ...)`. However, the derived `0zk` spending key lives encrypted on your Mac (wrapped by Apple Silicon **Secure Enclave ECIES + Touch ID / passcode** when available, or macOS Keychain / Windows DPAPI `.cloakvault`) and signs RAILGUN proofs in software. If this computer is compromised while unlocked, derived `0zk` funds are at risk. Users must explicitly check and acknowledge this disclosure (`disclosureAcknowledged == true`) before Cloak derives or stores keys.

- **USB-Only Transport (Bluetooth / BLE Hard-Blocked):** Only direct `usb_hid` connections (`IOHIDManager` USB transport on macOS; USB HID on Windows) are permitted. Bluetooth/BLE, NFC, and wireless transports are rejected fail-closed in both client UI and the sandboxed Rust engine (`NoBluetoothOrWirelessDerivation`).
- **Explicit Minimum Safe Version Allowlist (Fail-Closed):**
  - **Ledger Ethereum App:** `>= 1.11.0` (blocks older/vulnerable versions and unverified `0.0.0` responses).
  - **Ledger Firmware:** Nano S Plus `>= 1.1.0`, Nano X `>= 2.2.3`, Stax `>= 1.3.0`, Flex `>= 1.1.0`. Legacy **Ledger Nano S** is end-of-life and hard-blocked.
  - **Trezor Firmware:** Model One `>= 1.12.1`, Model T `>= 2.6.4`, Safe 3 `>= 2.7.0`, Safe 5 `>= 2.7.0`.
- **Cryptographic Signature Proof:** Before deriving keys, the Rust engine verifies strict EIP-55 on `deviceAddress` and checks `ecrecover(eip191(challenge(accountIndex)), signatureHex) == deviceAddress` (`NoUnverifiedSignatureDerivation`).

---

## 7C. Phase 5 Experimental PQ, Daisugi `devnet-0` & `leanPCS` Interoperability (`wallet/lean-interop`, `lean-pcs-experimental`)

> **Honest Experimental Status (Not Production / Not Zero-Knowledge in Milestone A):**
> All Phase 5 code lives behind `--features lean-pcs-experimental` and `CLOAK_SHIELDED_WALLET_DEV` (100% stripped from production `Cloak.app` `-DDARKBLOOM` builds). The standalone dual-licensed (`MIT OR Apache-2.0`) `wallet/lean-interop` (`cloak-lean-interop`) crate carries zero dependency on proprietary Cloak or GPL/BUSL code.
> - **Milestone A (`NonZkPrototypeGf192`):** The `leanEthereum/leanPCS` PR #15 prototype (`db77697f`) over `GF(2^192)` is **explicitly NOT zero-knowledge**. Local proving keeps witnesses on-device, but does not make the proof hiding; `cloak-lean-interop` and `ShieldedWalletLeanPcs.tla` **hard-block** `RealWalletNote` inputs under `NonZkPrototypeGf192`.
> - **Milestone B (`ZkWhirGf128V1`):** Gated until upstream ZK-WHIR over `GF(2^128)` and composed public outputs are finalized and reviewed.

- **Separately Pinned Protocol Bundles (`SpecFingerprint`):**
  - `daisugi-devnet-0` (`ethpandaops/daisugi-devnets @ abc42c65`, chain ID `701563864`, `eth_sendProofWrapper`, schemes `0x10`/`0x11`, Nethermind `af50ed19` — explicitly labeled `interoperatingExecutionClients = 1`).
  - `leanpcs-draft-pr15` (`leanEthereum/leanPCS @ db77697f`, `leanVM @ 5e77be1c`, `EELS @ 95094cfe`, `leanpcs_verifier` `keccak256(piop || piop_key)`, unified 31-zero-byte `get_deps_hash`).
  - `ethrex-eip8288-candidate` (`lambdaclass/ethrex @ efe722b2`, builder-first aggregation profile).
- **ERC-8499 Hash-Based Key Derivation (`derivation.rs`):** Implements `R = HKDF-Extract("HBKD/v1", BIP39-Seed)` + `HKDF-Expand(R, purpose || be32(account) || be16(L) || len8(name) || name || tail, L)` with HMAC-SHA512 (zero BIP-32/elliptic-curve steps). Enforces atomic pre-sign reservation for any stateful/few-time test scheme (Leafguard/JARDÍN) and fail-closed refusal on incomplete recovery (0xbow Privacy Pools).
- **Five-Layer Decomposed `CryptoPosture`:** Independently reports `accountAuthorization`, `applicationProofAndWrapper`, `privacyRailSpendAuth`, `noteEncryption`, and `recoveryAndUpgradeAuthority` so classical RAILGUN BabyJubjub/Groth16/X25519 layers are never mislabeled post-quantum.
- **Canonical Signing Hash vs. Clear-Signing Audit Digest & Zero Witness Egress:** Separates byte-exact upstream protocol signing hashes from `localClearSigningDigest` (ZKNOX + Ambire review-to-sign mutation guard) and blocks raw witnesses or unsalted witness hashes from crossing the wire.
- **Five-Stage EIP-8288 Aggregation Lifecycle:** `LocalAuthAndProofVerified` → `SubmittedToAggregator` (ack-only, never trusted as proof/inclusion) → `ReturnedAggregateVerified` (optional, requires `LocalVerifier`) → `IncludedInBlock` → `FinalizedUnderChainPolicy`.
- **Complete 11-Class Tor Request Inventory (`network_privacy_inventory.rs`):** Audits `rpc`, `quote`, `artifacts`, `poi`, `broadcast`, `aggregate`, `receipt_poll`, `recovery_scan`, `token_metadata`, `chainlink_oracle`, and `diagnostics` for distinct per-op `IsolateSOCKSAuth` credentials, zero `Referer`, zero TLS resumption, and fail-closed `502` on Tor outage (noting Tor vs. OHTTP trust models differ explicitly).
- **Formal Evidence Manifest (`formal/STATUS.md`, `formal/TRUST.md`, `formal/CLAIMS.json`):** Modeled on `Plonky3/Plonky3-lean`, separating bounded TLA+ wallet lifecycle verification (`ShieldedWalletLeanPcs.tla` + 5 planted-bug configs) from upstream cryptographic proofs and binary verification.

---

## 7D. Zcash Private Funds (Testnet Beta — Shielded-Only Custody & Tor-First Routing)

> **Honest Status:** Zcash Private Funds ships in **Testnet Beta** (`utest1…` shielded-only Unified Addresses). Mainnet is compile-time locked (`CLOAK_ZCASH_MAINNET_AUDITED`) pending Phase 4 independent cryptographic security audit. Full user & architecture reference: [`docs/zcash-wallet.md`](zcash-wallet.md) · Live QA guide: [`docs/zcash-testnet-qa.md`](zcash-testnet-qa.md).

- **Isolated 24-word ZIP-32 Custody & SQLCipher DB:** Uses an independent 24-word BIP-39 phrase (`zip32-nu7-ironwood`, `use_qsk = true`) and a separate random 32-byte SQLCipher key stored in device-only Keychain (`sh.regents.cloak.zcash-wallet.<network>`), Windows DPAPI, or Linux Freedesktop Secret Service / explicit ≥12-char passphrase (fail-closed refusal of `LocalKeyFile`). Never overlaps with 12-word EVM phrases or `.cloakvault` v1 exports; rejects BIP-39 passphrases fail-closed in Beta v1.
- **Process Confinement & Single-Endpoint Tor Tunnel:** SHA-256-pinned `cloak-zcash-wallet` (delivered via macOS Runtime Pack 4 `anon_funds_zcash` or verified Tauri sidecar) runs under macOS `sandbox-exec (deny network*)`, Windows `ProcessJobObject`, or Linux `PR_SET_PDEATHSIG` + `env_clear()`, routing strictly to one active TLS `lightwalletd` / `Zaino` `(host, port)` (`:443`, `:9067`, or validated TLS port `>= 1024`) over Tor by default (hard-blocked under `Local only`, Tor-locked under `Anon only`, fail-closed zero silent clearnet downgrade).
- **Exact Integer Zatoshis, Pre-Broadcast Journal & Inert Memos:** Enforces integer zatoshi arithmetic, session/route-bound 2-step review + OS owner approval, durable pre-broadcast SQLCipher commit (`SignAndPersist` → `Broadcast`) with `outcomeUnknown` reconciliation blocking accidental double-spends, and strictly inert plain-text memo rendering never forwarded to Chat or MCP. Formally modeled in [`formal/models/ZcashWalletLifecycle.tla`](../formal/models/ZcashWalletLifecycle.tla) (`SingleSqlcipherWorker`, `BroadcastErrorPreservesOutcomeUnknown`, `LockedNeverRevertsToReady`) plus `EmergencyLockdownUnsafeZcashLeak.cfg`.

---

## 8. Formal Verification (`formal/`)

Four bounded Everystate TLA+ specifications verify critical Shielded Wallet state transitions (with planted-bug counterexample configs and JSONL conformance traces, part of Cloak's 66 TLA+ configs across 15 state machines):
- `formal/models/ShieldedWallet.tla` — single-use quote binding, live pool fee recheck, full `eth_simulateV1` verification, view-only/offline gates, pending-op discard on failure, and liveness.
- `formal/models/ShieldedWalletBroadcast.tla` — `NoDoublePaymentOnBroadcasterRetry`, `BroadcasterFeeCapRespected`, `NoClearnetLeakUnderTorPolicy`, `NoUnverifiedArtifactInProver`, and liveness `BroadcastAttemptEventuallyResolves`.
- `formal/models/ShieldedWalletPhase3SwapAndAIFund.tla` — `NoReplayOrTamperedQuoteExecution`, `NoEphemeralReuseOrEOALinkage`, `NoExecutionOnStaleOracleOrExcessSlippage`, `NoClearnetSwapOrAIFundUnderAnon`, `NoEphemeralSweepToMainEOA`, and liveness `Phase3QuoteEventuallyResolves`.
- `formal/models/ShieldedWalletHardwareCustody.tla` — `NoBluetoothOrWirelessDerivation`, `NoUnsafeFirmwareOrAppDerivation`, `NoUnverifiedSignatureDerivation`, `NoUndisclosedOrUnwrappedKeyPersistence`, and liveness `HardwareDerivationEventuallyResolves`.

*Scope honesty:* Bounded TLA+ checks verify stated invariants inside the modeled bounds during CI/review. They are not run inside the desktop app at runtime and do not prove the full Rust/Swift implementation bug-free or replace an audit.

---

## 9. Proven vs. Not Yet Proven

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
| Live on-chain `eth_getLogs` RAILGUN `Shield`/`Unshield` pool scanner, real Kohaku per-UTXO unspent & spent notes (`notes_and_utxos`), encrypted `activity_history`, and live cryptographic self-audit (`privacy_audit`) | **Proven end-to-end** on local Anvil testchain (`wallet.rs`) + `ShieldedWalletPhase2Tests.swift` + `ShieldedWalletCrossLanguageParityTests.swift` |
| Phase 3 full-cycle zero-ETH gasless private swap (real on-chain ETH settlement >= `minBuyAmount`), tampered SHA-256 & replay refusal, multi-round 1-click Private AI funding across restart (`addressIndex 0 -> 1`), and stranded-funds-proof ephemeral sweep back into `0zk` (`EOA nonce == 0`, `0 USDC` on main EOA) | **Proven end-to-end** on local Anvil testchain (`wallet.rs`) + `ShieldedWalletPhase3Tests.swift` + `ShieldedWalletCrossLanguageParityTests.swift` + `ShieldedWalletPhase3SwapAndAIFund.tla` |
| Cross-language Rust <-> Swift canonical `exactQuoteSha256` golden vectors & live compiled `cloak-wallet` subprocess JSON-RPC round-trip | **Proven** in `phase3_swap_ai.rs` + `ShieldedWalletCrossLanguageParityTests.swift` |
| Automatic multi-broadcaster failover (dead primary with distinct `0zk` -> on-chain nullifier check -> re-prove with shared-nullifier mutual exclusion -> healthy fallback -> confirmed in one `send()` with `EOA nonce == 0`) | **Proven end-to-end** on local Anvil testchain (`wallet.rs`) |
| True 2-hop 1-click Private AI activation (`0zk -> ephemeral HD -> MOCK_AI_ESCROW`, `9.975 USDC` arrived at escrow, ephemeral drained to `0`, `main EOA nonce == 0`) | **Proven end-to-end** on local Anvil testchain (`wallet.rs`) + `ShieldedWalletHardwareCustodyTests.swift` |
| CoW GPv2 Ethereum mainnet EIP-712 domain separator (`0xc078...8943`), `GPv2Order.TYPE_HASH` (`0xd5a2...e489`), ephemeral ECDSA `ecrecover`, Across v3 `depositV3` (`0x7b939232`) + `RelayAdapt.multicall`, and mainnet fail-closed `CLOAK_SHIELDED_MAINNET_EXECUTE=1` gate | **Proven** in `real_rails.rs` unit tests |
| USB-only Ledger/Trezor hardware-derived custody (Bluetooth/EOL/unsafe-version/disclosure/bad-sig fail-closed, mock-HID APDU/wire framing, live Anvil deposit & cross-model deterministic recovery, `ShieldedWalletHardwareCustody.tla`) | **Proven end-to-end** with local mock-HID on Anvil (`wallet.rs`) + `ShieldedWalletHardwareCustodyTests.swift` + `ShieldedWalletHardwareCustody.tla` |
| Physical USB Ledger/Trezor device tap on real hardware, or live mainnet/Sepolia `public_broadcaster`, `relay_adapt_7702`, CoW Protocol, Across, Arbitrum/Polygon RAILGUN pools, or Private AI funding with real funds | **NOT proven yet** — awaiting physical hardware & explicit mainnet authorization |
| Independent third-party security audit of `kohaku-rs` & `cloak-wallet` | **NOT completed** |
