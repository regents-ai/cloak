# Tacit in Cloak

## Desktop 0.12.x source · offline Pay review

In **Private → Tacit**, the shared desktop UI (`pack-private-crypto`) checks public addresses and exact ETH amounts. Enter the original recipient yourself. An agent can give you a comparison code without reading the form. Compare all five groups. A different amount, address or optional key commitment should change the code. Stop on a mismatch. Clearing the fields, locking Private or switching rails removes the preview. Saved drafts are separate.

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

All Tacit, STARFISH V2, Swarm Node, and ERC-8810 preview surfaces are strictly compile-time gated and compiled **out** of release builds:

- **Rust crates (`cloak-core`, `cloak-door`, `cloak-ffi`):** `--features dev-private-funds`
- **macOS Swift (`RegentsCloak`, `CloakChat`, `CloakDoor`):** `-Xswiftc -DCLOAK_DEV_PRIVATE_FUNDS`
- **Build scripts:**
  - `./app/build.sh dev <Letter>` enables `-DCLOAK_DEV_PRIVATE_FUNDS` and calls `./scripts/build_cloak_ffi.sh release --dev-private-funds`.
  - Release builds omit both flags, and `scripts/build_cloak_ffi.sh` (`FORBIDDEN_RE` including `erc8810|tacit|starfish|aztec|dev_private_funds`) + `scripts/verify_prod_exclusion.py` verify zero preview symbols or strings exist in release Mach-O binaries or static libraries.
- **No runtime env-var unlock:** Release binaries have no environment variable or hidden toggle that reveals Tacit/STARFISH or Private Funds dev previews.

### Verified Mainnet Contracts (STARFISH V2 & ERC-8810)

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
