# Tacit in Cloak 0.12

## Native Starfish Beta wallet

Money → Tacit uses [Tacit’s Rust wallet](https://github.com/z0r0z/tacit/tree/7bacc0a480fab812c097dcaa84cba5a650963b77/contracts/starfish/wallet), ledger and spend prover in the desktop process. No terminal, Node, browser, separate SDK installation or Ziren block prover is needed for a wallet proof. In Mac beta 4, start with a disposable test identity. Cloak can prepare and export a proof. Transfer signing and broadcast remain separate.

### Setup

Open **Money → Tacit** and unlock the wallet area. Each profile holds one Starfish wallet. Setup cannot overwrite it.

- **Choose account…** lists available local Ethereum accounts. Check the full address and use **Next** to switch. For a new identity, choose **Sign and open**. To recover a previous Ethereum-based Tacit V2 identity, copy its public Starfish Beta address or `tacit2:` fingerprint and choose **Paste and compare…**. Confirm the account through the operating system. A mismatch stops setup before saving.
- **Create** generates an independent wallet and requires an encrypted backup. Choose this for separation from your Ethereum identity.
- **Restore** opens a Cloak Starfish backup. **Import root** takes the original 32-byte Tacit V2 root as 64 hex characters. Never paste a mnemonic, Ethereum private key, signature or derived seed into this field.

**Treat the Tacit signature like a spending key.** Cloak signs only Tacit’s fixed [V2 identity message](https://github.com/z0r0z/tacit/blob/7bacc0a480fab812c097dcaa84cba5a650963b77/dapp/identity-message.js#L20-L33) locally during Ethereum setup. Anyone who obtains the same signature can regenerate the same [Starfish root](https://github.com/z0r0z/tacit/blob/7bacc0a480fab812c097dcaa84cba5a650963b77/contracts/starfish/wallet/src/keys.rs#L104-L111). Never sign it for another site or share it with an agent. Reusing the signature across apps reuses the identity. A different signing method can produce a different wallet, even for the same address.

Cloak seals only the derived root in the Starfish vault. Archiving the Ethereum account prevents new setup with that account while archived. Changing the default, archiving or unarchiving leaves a configured Starfish wallet usable. Archiving cannot revoke a signature or protect a compromised identity.

Choose **Back up…** for any configured wallet. Enter a strong passphrase of at least 12 characters twice. Save the encrypted `.cloakstar` file in a private folder. Cloak reads it back to verify it. Store the passphrase separately. This file recovers only the Starfish root. Keep the original Ethereum backup and track pending spends separately.

Choose **Receive** and compare the fingerprint with an independent record. Share the full address. Enable Tor and choose **Scan notes**. Two public Ethereum endpoints must agree on the finalized block, contract state and published history. The app replays that history and decrypts notes locally. No wallet address goes to either endpoint. A failed scan produces no usable checkpoint. Agreement cannot independently prove Ethereum finality or block validity.

### Review and prove

1. Choose ETH, TAC, DAI or wstETH and enter the amount. **Deposit** takes tokens. **Send** and **Withdraw** take pool shares. For Send, copy the full Beta address first. For Withdraw, copy the Ethereum destination first. Confirm the displayed fingerprint or address independently.
2. Alternatively, an authorized local agent can use `cloak_starfish_propose_tx` with the separate `draft_starfish_tx` grant. Copy the draft from Private Inbox and choose **Paste proposal**. An agent cannot load the wallet, see balances, approve or request a proof.
3. For deposits copy your Ethereum refund address. Choose **Check details**. Review the wallet, asset, amount, recipient, fee, rate and public payout or refund. Choose **Approve and save** and confirm through the operating system. Keep the output private on encrypted storage. Anyone with a spend proof may be able to spend the notes. No transaction is signed, sent to a leader or submitted on chain by Cloak.
4. Scan again before another payment. After a reservation, cancellation or an interrupted export can leave the inputs blocked. Reconcile against pending activity and fresh history. A restored wallet cannot see reservations made on another machine. Never use two copies concurrently. A completed export provides no evidence of settlement.

A Tor disconnect stops an active history scan. Reconnect Tor and scan again.
If you cancel a proof, wait for it to stop. Check saved files and reserved notes before preparing another transfer.

### Frozen pools

Scan a frozen pool and choose **Review exit**. Copy the original lowercase payout address and choose **Check details**. Select a JSON file with just the [recovery evidence object](../wallet/starfish-worker/RECOVERY.md) for the exact scan timestamp. Independently verify its reads at the displayed Ethereum block. The app checks commitment and binding delays, prepares batches of up to five notes and can prepare credit withdrawals. It never constructs a binding that exposes private keys. Binding and submission remain external.

### Integration

The [Rust wallet library](../wallet/starfish-native) contains replay, proof construction, recovery, encrypted backups and sealed storage. The desktop workspace pins its dependencies. Cloak’s desktop service handles the Tor read, session checks, owner prompt, proof lease and export. The engine can be tested independently of the graphical application.

### Scope

Cloak adds an agent Inbox with separate permissions, a local owner check and OS-backed reservations. Compared with the upstream web wallet, setup and proving require no extra runtime, but direct settlement, live leader checks and automatic recovery evidence collection are unavailable. OS keychain availability, full UI interaction and settlement on release hardware remain unqualified. On Mac, Windows and Linux this is **implemented in source**, unreleased and inactive until setup. Production enforcement remains unverified.

The [optional offline worker and separate block prover](../wallet/starfish-worker/README.md) remain available for compatibility. An imported report is display-only. The Alpha addresses below are historical.

## Offline Pay review

In **Money → Tacit**, the shared desktop UI (`pack-private-crypto`) checks public addresses and exact ETH amounts. Enter the original recipient yourself. An agent can give you a comparison code without reading the form. Compare all five groups. A different amount, address or optional key commitment should change the code. Stop on a mismatch. Clearing the fields, locking Private or switching rails removes the preview. Saved drafts are separate.

The [Tacit address codec](https://github.com/src-company/tacit/blob/f8af997/dapp/tacit-address.js) defines long Bech32m addresses. Cloak checks the checksum, padding, known field layout, pool presence and compressed secp256k1 public keys. The two remaining pool keys are opaque. Cloak rejects unknown flags, other networks, names and links. A PQ commitment signals that a matching key is needed. Cloak cannot verify that key, ownership, payment proofs, fees or available funds. See the [Pay privacy boundaries](https://github.com/src-company/tacit/blob/f8af997/docs/EVM-POOL.md).

### Local MCP

Use `tools/list` on the local `/v1/context/mcp` connection to confirm availability. Both tools require exactly `address`, `amountEth` (a positive decimal string with up to 18 fractional digits, bounded to unsigned 128-bit wei) and `chainId` (integer `1`). Use only a public address. Never submit a gift link or seed.

| Tool | Per-app grant | Result |
| --- | --- | --- |
| `cloak_tacit_check_pay` | `check_tacit_pay` | Format, exact wei, notice and comparison code. Reads no projects or wallet data. |
| `cloak_tacit_draft_pay` | `draft_tacit_pay` for Private Inbox | Receipt, item ID and comparison code. Saves amount and code without the address. A folder-only grant is refused. |

Prefer a single-use grant. These narrow grants cannot read saved projects or write arbitrary notes. Existing project and draft grants cannot authorize these tools. Both tools are excluded from remote leases. Neither can sign, submit, reserve funds or queue a wallet proposal. A draft receipt records a note only. Share its code with the owner and check the inbox before retrying an interrupted write.

For a reproducible check, use the public `bp` vector in [the fixtures](../reference/fixtures/tacit-pay.v1.json) with `"0.01"` ETH and chain `1`. Expect `5a16-67df-5228-5f5e-cd18`. The display code uses the first ten SHA-256 bytes over `cloak-tacit-pay-review-v1\0ETH\0`, big-endian chain ID (8 bytes), big-endian wei (16 bytes) and the lowercase address. It is public comparison data and grants no authority.

## Earlier dev preview

The following notes describe the earlier preview build and its own gates. For the Rust desktop use the feature flags and tool discovery above.

### Compile-Time Release Exclusion Gate

The legacy Tacit, STARFISH V2, Swarm Node, and ERC-8810 preview surfaces were strictly compile-time gated and compiled **out** of release builds:

- **Rust crates (`cloak-core`, `cloak-door`, `cloak-ffi`):** `--features dev-private-funds`
- **macOS Swift (`RegentsCloak`, `CloakChat`, `CloakDoor`):** `-Xswiftc -DCLOAK_DEV_PRIVATE_FUNDS`
- **Build scripts:**
  - `./app/build.sh dev <Letter>` enables `-DCLOAK_DEV_PRIVATE_FUNDS` and calls `./scripts/build_cloak_ffi.sh release --dev-private-funds`.
  - Release builds omit both flags, and `scripts/build_cloak_ffi.sh` (`FORBIDDEN_RE` including `erc8810|tacit|starfish|aztec|dev_private_funds`) + `scripts/verify_prod_exclusion.py` verify zero preview symbols or strings exist in release Mach-O binaries or static libraries.
- **No runtime env-var unlock:** Release binaries have no environment variable or hidden toggle that reveals Tacit/STARFISH or Private Funds dev previews.

## Legacy Alpha contracts (STARFISH V2 & ERC-8810)

| Contract | Ethereum Mainnet Address | Role |
|---|---|---|
| `TacitBlocksV2` | `0x0000000000000c9e1d42cbd694a1dd3715e22d83` | Yield-bearing 4-asset (`ETH`/`TAC`/`DAI`/`wstETH`) dual-leg pool |
| `TacitSeatsV2` | `0x000000000001d9435df37952cec1fa0745303698` | `1,000 TAC`/seat relayer seat staking (`10 min` exclusive window) |
| `TacitV2Boxes` | `0x000000000000405778dce503380cfc52cd3b4116` | Single-use `CREATE2` EIP-712 deposit boxes (never reuse) |
| `TacitV2Zap` | `0x0000000000002b78a4b9cdfc4578cd47576b6d16` | Permit2 + 1-tx `ETH -> wstETH` double-yield shield |
| `ZirenBlockVerifier` | `0x000000000001a487b4bf52ac31f5f678f6375644` | Leg 0 entry (WHIR over KoalaBear + 30-round Poseidon2) |
| `Ziren Verifier` | `0x00000000000142412d89f92d9bb215f96cf8741d` | Hash-based STARK verifier (`3-tx` settlement) |
| `SP1BlockVerifier` | `0x0000000000014948b52365a4bf3456aa6cd4a5a1` | Leg 1 entry (Groth16 BN254; 7-day one-way drop timelock) |
| `SP1 Verifier` | `0x0000000000018f42cc24fb231a34e79ab7a88ff4` | Keyed by 283-contribution Praxis ceremony |
| `TacitV2Hasher` | `0x000000000001ff6d6228b14c7120565e801fbc0e` | On-chain Poseidon2 for trustless 30-day exodus |
| `PQRecoveryRegistry` | `0x0000000000002128fD14004c9f5EA831e93f2022` | ERC-8810 ML-DSA-44 backup registry (Ethereum, Base, Arbitrum, OP) |

### Honesty & Security Invariants

1. **Quantum posture (`docs/QUANTUM-STATUS.md`):**
   > V2 block proofs on the Ziren leg are hash-based, with no known quantum attack. Their parameters are chosen for a stated target under named assumptions, and a complete quantum security proof does not exist yet. Note memos are hybrid ML-KEM-768 and secp256k1, so reading one takes breaking both.
   Cloak never claims "proven post-quantum", "NIST security category", or "128 quantum bits", and notes that ECDSA exit accounts and reused deposit boxes are outside PQ scope.
2. **Zero External Network in Phase 2A Preview:**
   - The preview makes zero external HTTP/RPC requests (eliminating any clearnet IP or address-leak vector).
   - The only network action is an explicit, user-clicked loopback health probe of `http://127.0.0.1:47815/health` (`bypassProxies: true`, `<= 1 MiB` response cap, immediate `invalidateAndCancel()` on cancel/teardown, disabled while `Offline Session` is enforced).
3. **Offline Archive Verifier & Ceremony Pre-Flight:**
   - Offline archive verification checks canonical JSON shape, `SHA-256("tacit-v2-list" || tag || count_be64 || bytes)` commitments, state-chain continuity, strictly unique ordered moves (`rec <= last_move` rejected), and `u128` migration totals. It explicitly does **not** verify SP1 or Ziren ZK proofs.
   - BLS12-381 Phase-1 ceremony pre-flight checks `>= 22 GB` free disk, `>= 4` CPU cores, `ServingQoS` (battery/Low Power Mode/thermals/quiet hours), pinned `darwin-arm64` SHA-256 (`773f9513be4d195e31d1ff07ced00a7c4e83d3142c5240469be1f26f956dc626`), and explicit opt-in acknowledging raw HTTP transport (`http://136.36.139.116:18518`).
   - Live CreateX `CREATE3` salt mining and ceremony execution bind cleanly in Workstream A once payout wallet + Tor submission lands.
4. **Unified Lifecycle Teardown (`PrivateFundsLifecycle`):**
   - Window close/hide/miniaturize, Mac sleep, display sleep, sphere/rail change, security profile change (hard-locking EVM on downgrade to `.localOnly`), project profile switch, offline enforcement, emergency lockdown, and app quit all increment `sessionGeneration`, wipe volatile Tacit state, stop mining/probing, release wake locks, and clear Cloak-owned clipboard secrets.
5. **Cloak Door MCP (`cloak_tacit_review`):**
   - Compiled only under `dev-private-funds` / `CLOAK_DEV_PRIVATE_FUNDS`, local-only (blocked on Remote MCP Bridge leases), requires `write_drafts` permission, and strictly refuses folder-scoped grants (Private Inbox only). Zero wallet or key access.
6. **Multi-Chain Wallet Handoff (Workstream A):**
   - Live Tor-routed Ethereum/Base/Arbitrum/OP RPC queries, shielded STARFISH deposits/sends/exits (`tacit-wallet-v2`), 1-click Keychain ML-DSA-44 ERC-8810 registration, and `127.0.0.1:8742/v1/wallet/*` agent execution bind cleanly once the dedicated multi-chain wallet (`EVM + Bitcoin + Solana + Zcash`) registers its adapter with `PrivateFundsLifecycle`.
