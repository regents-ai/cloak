# SEAL Sepolia Private Rail Guide (`0.12.0`)

Cloak's **SEAL** rail integrates [Polylog Labs' SEAL (`seal-mono-repo`)](https://github.com/Polylog-Labs/seal-mono-repo) natively on **macOS, Linux, and Windows** as a **Sepolia testnet preview** (`chainId 11155111`).

> **Testnet Preview Only:** Ethereum mainnet is compile-locked off (`CLOAK_SEAL_MAINNET_AUDITED`) until upstream SEAL deploys audited mainnet contracts and closes its `SECURITY.md` release obligations.

## What Works Today

- **12 Pinned Sepolia Positions (21 Pinned Code Hashes):**
  - **Private Cash (Idle):** `ETH`, `USDC`, `USDT`, `WETH`, `WBTC`, `wstETH`, `EURC`
  - **Private Aave Earn:** `ETH`, `USDC`, `USDT`, `wstETH`, `EURC`
- **Dedicated Sepolia Signer Custody:** Created inside Cloak's cross-platform `SecretStore` (macOS Keychain, Linux Secret Service / sealed local key, Windows DPAPI) behind OS Owner Presence.
- **Two-Step Quoted Operations:** Deposit, Private Cash ↔ Private Aave Earn conversion (filtered to convertible assets), Public Withdraw, and Note Consolidation all quote live minimums (`minShares` / `minAssets`) before proving and executing.
- **Private Payments:** Live SPEC §4.13 `SEAL_…` validation, **7-Day Reclaimable** (default) vs **Final Direct** sends, dry-run plan check, payment file import, and pending payment **Claim** / **Reclaim**.
- **RFQ Receiving Precommitments:** Generates real receiving precommitments for counterparty RFQ settlement. *(Live hosted RFQ maker quote discovery is not exposed in upstream `seal-cli` yet.)*
- **Offline Encrypted Backups (`0600`):** Export and verify AES-256-GCM backups even while **Local only** or **Offline Session** is enabled.

## Setup (No Environment Variables Required)

1. **Connect Cloak Tor:** Open **Private Funds → SEAL** with Cloak's isolated Tor transport active. All Sepolia RPC calls route through Cloak's authenticated loopback bridge over Tor—never clearnet.
2. **Install or Pin the `seal` Worker Binary:**
   - **Recommended:** Click **Install over Tor** on **SEAL Runtime Pack (`anon_funds_seal`)** when published for your release build. Cloak verifies the archive and binary SHA-256 against the bundled signed `manifest.json`.
   - **Local Build Alternative:** Build `seal` from upstream `Polylog-Labs/seal-mono-repo` with:
     ```bash
     ./scripts/build_seal_dev_runtime.sh --repo /path/to/seal-mono-repo --out-dir /path/to/out
     ```
     Copy the printed 64-hex SHA-256 into **Overview → Verified SEAL Worker Binary** and click **Pick & Pin Local Binary…**.
3. **Create & Fund Your Sepolia Signer:** Click **Create Sepolia Signer**, copy the signer `0x…` address, and send it Sepolia testnet ETH (for gas and deposits) or Sepolia test ERC-20 tokens from a Sepolia faucet.
4. **Create or Restore Your SEAL Account:** In **Backup & Recovery**, click **Create New Account** (save the one-time 24 words immediately) or restore existing 24 words.

## Why 24 Recovery Words Alone Are Not Enough

Your 24 recovery words rebuild on-chain notes for your account, **but they do not recover**:
- Off-chain RFQ legs and receiving precommitments
- Peer payment memos (reclaimable or final direct)
- Pending outgoing payment records

After activity, open **Backup & Recovery** and click **Export 0600 Backup…**. Export runs against an offline `eth_chainId`-only loopback stub (zero external network traffic), verifies the encrypted AES-256-GCM envelope, and writes atomically with owner-only `0600` permissions.

## OS Confinement & Honest Disclosures

- **macOS:** `sandbox-exec` restricts writes to SEAL's state directory and restricts TCP to Cloak's per-run authenticated loopback RPC port.
- **Linux:** `bubblewrap` namespaces + Landlock ABI v4+ (kernel `>= 6.7`) restrict filesystem writes and TCP connections to Cloak's loopback RPC port.
- **Windows:** Single-process kill-on-close Job Object (with all 8 UI restrictions), `CREATE_NO_WINDOW`, cleared environment, and authenticated loopback RPC bridge.
- **Prover Memory:** SEAL proving requires at least `750 MiB` of available RAM via Cloak's `MemoryGovernor`. Pause local AI models if headroom is low.
- **Cryptographic & Visibility Boundaries:** SEAL uses a hash-based SNARK with zero ASPs and zero protocol viewing keys. Upstream proof bounds remain conditional while joint Fiat-Shamir and refinement reviews are open; classical analysis gives no numerical quantum forgery bound. Stablecoin issuers can restrict idle and Aave holdings. Deposits, withdrawals, and settlement timing remain public on Sepolia; RPC providers see network requests (over Tor), relayers see submitted actions, and hosted RFQ makers see requested positions, amounts, and accepted taker legs.
