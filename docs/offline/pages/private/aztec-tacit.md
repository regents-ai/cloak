# Aztec Stage 1 & Tacit / STARFISH

Use **Private** to explore Aztec on a sandbox or testnet, Zama and SEAL on Sepolia, or a Tacit archive.

> **Preview only.** These integrations do not support mainnet transfers.

Choose the network shown on the card. If an action needs an optional pack, Cloak lists it separately.

## Before you start
- Check which network, account and token a request uses before approving it.
- Some actions need a separate download. If Cloak cannot verify a required pack, the action stays unavailable.
- If an operation is interrupted, check its history before trying again.

## 1. Zama Confidential Tokens

Open **Private → Zama** to review a Sepolia proposal or manage balance access. A proposal alone never sends tokens.

1. **Draft a confidential payment without sharing your balance:** Local connected agents inspect public token policies (`cloak_zama_status`), read non-secret activity (`cloak_zama_list_activity`), and draft payment proposals (`cloak_zama_propose_payment`) for your review in **Assets**—without seeing your decrypted balance, changing permissions, or signing. Reading a decrypted balance (`cloak_zama_read_balance_status`) is rejected (`403`) until you grant temporary per-token read access in **Access** (revocable in one click).
2. **See who can actually see or spend your tokens (and why Zama stays off under `Anon only`):** Zama encrypts token balances and transfer amounts, while wallet addresses, transaction activity, and public/confidential conversions remain visible on-chain—so Cloak allows live Zama in **All modes** only and blocks it under **Anon only**, **Local only**, and **Offline Session**. **Access** separates **People or services allowed to read**, **Apps allowed to spend**, and **Token-level observers** checked against Zama's official on-chain registry (`isValid`), refusing revoked wrappers and reporting **Unknown** whenever an on-chain check has not run.
3. **Restart-safe conversions and clean teardown:** Two-step **Make confidential** and **Convert to public** flows persist non-secret operation state in an owner-only **Activity** journal, marking interrupted conversions **Needs reconcile** and blocking duplicate submissions. Locking or switching privacy modes stops the zero-network Seatbelt worker and clears revealed balances from RAM immediately. Reference: [Zama Confidential Wrapper Docs ↗](https://docs.zama.org/protocol/protocol-apps/confidential-tokens/confidential-wrapper).

## 2. SEAL

In **Private → SEAL**, select Sepolia. Install the optional pack over Tor or choose a local SEAL executable and pin its hash.

1. **Send a private Sepolia payment with 7-day recovery:** Private sends default to **Reclaimable (7 days)** so if a recipient never claims funds privately, you can reclaim them after 7 days (or choose **Final Direct** when desired). Cloak validates `SEAL_…` addresses locally against SPEC §4.13, checks Tor and `>= 750 MiB` prover RAM headroom via `MemoryGovernor`, and requires OS Owner Presence (Touch ID, Windows Hello, or Polkit) before executing inside an OS-confined worker (macOS `sandbox-exec`, Linux `bubblewrap` + Landlock v4+, Windows kill-on-close Job Object) restricted to Cloak's authenticated loopback Tor RPC bridge.
2. **Track Private Cash and Private Aave Earn across 12 pinned Sepolia positions:** Displays **Private Cash** (`ETH`, `USDC`, `USDT`, `WETH`, `WBTC`, `wstETH`, `EURC`) alongside **Private Aave Earn** (`ETH`, `USDC`, `USDT`, `wstETH`, `EURC`) across 12 pinned Sepolia positions (21 pinned deployment code hashes) using a dedicated Sepolia signer stored in Cloak's `SecretStore`. Deposits, withdrawals, and settlement timing stay public on Sepolia; shielded transfers use a hash-based SNARK with zero ASPs and zero protocol viewing keys (proof bounds remain conditional while upstream joint Fiat-Shamir and refinement reviews are open).
3. **Back up what 24 recovery words miss (works offline):** Your 24 recovery words alone do **not** recover off-chain RFQ legs, peer payment memos, or pending outgoing payments. **Export 0600 Backup…** works even under **Local only** or **Offline Session**, requires OS Owner Presence, runs verified `seal account export` against an offline `eth_chainId`-only loopback stub, verifies the AES-256-GCM archive, and writes atomically with `0600` owner-only permissions. See [SEAL Sepolia Private Rail Guide](/docs/guides/seal-private-rail).

## 3. Aztec Private Preview

Choose **Sandbox** or **Testnet** in **Private → Aztec**. Install the Aztec pack before creating or unlocking an account.

- Check the network shown for your zk.money handle before requesting funds or preparing a bridge transfer.
- The separate runtime runs locally. Cloak verifies the package and handles network access over Tor.
- Review public disclosures before approving them. After a dropped connection, check for an existing transfer before retrying.

## 4. Tacit & STARFISH V2

Inspect archives with Tacit. A verified archive does not mean a deposit or payment was made.

- **Offline archive continuity & live Tor inspection:** [Tacit STARFISH V2 ↗](https://tacit.finance/starfish/) pairs a hash-based STARK leg (**Ziren / WHIR** over KoalaBear and Poseidon2) with an **SP1 Groth16** leg and hybrid **ML-KEM-768 + secp256k1** memos. In Cloak `0.11.2`, verify STARFISH V2 archive JSON structure, SHA-256 commitments, and state-chain continuity offline *(checks archive integrity/continuity only—does not verify SP1 or Ziren ZK proofs)*, inspect Ethereum mainnet contracts (`TacitBlocksV2`, `TacitSeatsV2`, `ZirenBlockVerifier`, `SP1BlockVerifier`) and 4-chain **ERC-8810** ML-DSA-44 `PQRecoveryRegistry` coverage over Tor, run local Seatbelt-confined Swarm pre-flight (`>= 22 GB` disk, QoS, pinned binary SHA-256), and let local agents prepare read-only reviews via `cloak_tacit_review` with zero wallet access.
- **Honest quantum notice:** Per Tacit's published quantum status, Ziren block proofs are hash-based with no known quantum attack under stated assumptions, a complete quantum security proof does not exist yet, and standard ECDSA exit accounts remain outside post-quantum scope.

## Try combining with…

- [Private Funds Overview & Guardrails](/docs/cloak/private) — compare live-capable Privacy Pools v2, RAILGUN preview, Zcash Testnet, and dev-gated tracks side by side.
- [Privacy Pools v2 Explained](/docs/cloak/private/privacy-pools-v2) — ASP-independent ragequit, unconditional verifier checks, and Base/L2 ENS over Tor.
- [Kohaku, PQAI & Agent Money](/docs/cloak/private/kohaku-pq-ethereum) — explore Cloak's dev-gated LeanSPHINCS and EIP-8141 Frame experiments.

<details class="docs-agent-details">
<summary>More Details</summary>

**For connected agents**

- Request only the access a task needs. The owner reviews actions separately.
- Use `cloak_aztec_status` to distinguish account state from runtime availability.
- Use `cloak_zama_status` and `cloak_zama_list_activity` for Zama. Balance access requires a grant for that token.
- For SEAL, keep recovery information with the owner. Never send recovery words to an agent.
- Use `cloak_tacit_registry` and `cloak_tacit_journal_status` to inspect local Tacit state.
- Report a pending review, a submitted request and a confirmed result separately.

</details>
