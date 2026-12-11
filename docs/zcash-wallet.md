# Zcash Private Funds Wallet in Regents Cloak

> **Status (`v0.10.6 Beta` — Testnet Beta):** Cloak’s Zcash wallet ships in **Testnet Beta** (`utest1…` shielded-only Unified Addresses). **Zcash Mainnet is compile-time locked** (`CLOAK_ZCASH_MAINNET_AUDITED`) and cannot be enabled until Phase 4 independent cryptographic security audit completes. Never rely on Testnet Beta builds for real Mainnet funds.

Regents Cloak includes an isolated, **shielded-only Zcash (ZEC)** wallet alongside its EVM shielded rails (**Settings → Private Funds Wallet → Zcash (ZEC)** on macOS, Windows 11, and Linux). It runs a standalone, SHA-256-pinned Rust worker (`cloak-zcash-wallet`) inside an OS-confined process with an encrypted **SQLCipher** database, an independent **24-word ZIP-32** seed, and **Tor-first** `lightwalletd` / `Zaino` routing.

---

## Quickstart

1. **Open Private Funds Wallet**
   - In Regents Cloak, open **Settings → Private Funds Wallet** (and accept the local Cloak Private Funds Beta Terms if prompted).
   - Switch the rail selector at the top from **EVM Shielded** to **Zcash (ZEC)**.
2. **Install the verified Zcash runtime (once)**
   - **macOS:** Click **Install over Tor** (or click **Create 24-word Wallet** / **Restore 24-word Seed…** to install inline with live progress and a clickable GitHub source URL) to download Runtime Pack 4 (`anon_funds_zcash`). Cloak blocks wallet creation and restoration fail-closed until both the archive and binary SHA-256 verify as `.ready` (rejecting missing or `.stalePin` binaries on disk).
   - **Windows & Linux:** Uses the SHA-256-pinned `cloak-zcash-wallet` sidecar verified at launch by `verify_zcash_sidecar_pin`.
3. **Create or restore a 24-word Zcash wallet**
   - **Create:** Generates a fresh 256-bit **24-word BIP-39 / ZIP-32** seed (`use_qsk = true`), records your **birthday height**, and verifies 3 words before saving to your device’s secure vault.
   - **Restore:** Enter an existing **24-word** Zcash phrase and optional birthday height (leaving birthday height blank scans from network activation; providing your saved birthday height makes syncing significantly faster).
   - *Important:* Existing 12-word EVM phrases and `.cloakvault` v1 backups are **never** valid for Zcash.
4. **Receive Testnet ZEC**
   - Copy your **Shielded-Only Unified Address** (`utest1…`) or scan its QR code (or click **Get Testnet ZEC** on an empty Testnet wallet to copy your `utest1…` address and open `https://faucet.testnet.z.cash` after confirming the external-browser privacy notice). Cloak issues shielded-only receivers (Orchard) and **never** exposes a transparent `t`-address.
   - Click **Sync** to scan shielded blocks over Tor.
5. **Send privately with 2-step review**
   - Paste a shielded Unified Address (`utest1…`) or ZIP-321 URI (`zcash:…`), enter an exact ZEC amount (up to 8 decimal places), and add an optional encrypted memo (up to 512 UTF-8 bytes).
   - Click **Review Send** to inspect the exact recipient, pool/privacy effect, network fee, total in exact integer zatoshis, expiry height, and transport route, then confirm with **Touch ID / Mac password** (macOS), **Windows Hello** (Windows), or **Polkit** (Linux).

---

## Architecture & Security Boundaries

### 1. Strict Custody Isolation (Seed, DB Key, and Vault)

Zcash custody is completely separated from Cloak’s EVM wallets (Venice, Boundless, Surplus, Arc, zkAPI, RAILGUN, Privacy Pools v2):

- **Dedicated 24-word ZIP-32 seed:** Requires an independent 24-word BIP-39 phrase (`zip32-nu7-ironwood`, quantum-safe key flag `use_qsk = true`). Passing a 12-word EVM phrase fails closed (`requires24WordSeed`).
- **BIP-39 passphrases fail closed in Beta v1:** Entering a non-empty BIP-39 passphrase is explicitly rejected (`unsupportedPassphrase`) rather than silently deriving a different wallet with an empty passphrase.
- **Separate 32-byte SQLCipher DB key:** At wallet creation/restore, Cloak generates a random 32-byte key stored separately from the seed. Every local `.sqlite` wallet file is encrypted with SQLCipher — live QA asserts zero plaintext `SQLite format 3` headers, addresses, or seed bytes on disk.
- **Separate recovery exports:**
  - `.cloakvault` v1 covers EVM keys (`venice`, `tempo`, `arc`) only — **never** Zcash.
  - Zcash uses its own 24-word seed + birthday height, and on macOS can export an owner-only (`0600`) encrypted **`.cloakzcash`** recovery file (`regents-cloak-zcash-recovery` v1, PBKDF2 + ChaCha20-Poly1305, ≥12-character passphrase, bundling `birthdayHeight` and `use_qsk` metadata).

#### Platform Secret-Backing Matrix

| Platform | Sealed Seed & DB Key Storage | Owner Approval | Fail-Closed Rule |
| --- | --- | --- | --- |
| **macOS** | Device-only Keychain (`sh.regents.cloak.zcash-wallet.<network>`, `kSecAttrAccessibleWhenUnlockedThisDeviceOnly`, never synced to iCloud) | `LAContext` Touch ID / Mac password | Never falls back to plaintext files; clipboard secrets clear automatically after 30s (`TransientType` + `ConcealedType`, `changeCount`-guarded) |
| **Windows 11** | Windows DPAPI (`CryptProtectData`, per-user device-bound) | Windows Hello / OS user prompt | Process confined with `ProcessJobObject` + `CREATE_NO_WINDOW`; clipboard clears after 30s |
| **Linux** | Freedesktop Secret Service (`org.freedesktop.secrets`: GNOME Keyring / KWallet) **or** explicit ≥12-char unlock passphrase | Polkit / OS owner prompt | **Refuses** silent `SecretBacking::LocalKeyFile` fallback (`LocalKeyFileForbidden`) when Secret Service is unavailable |

---

### 2. Process Confinement & Tor-First Single-Endpoint Routing

Every platform runs `cloak-zcash-wallet` as an isolated child process speaking line-delimited JSON-RPC (`schemaVersion: 1`) over `stdin`/`stdout` with strict SHA-256 verification before spawn:

- **macOS:** Verified by `SandboxedZcashTransport.verifyBinaryPin` (constant-time SHA-256 check; rejects missing pins, hash mismatches, directories, and symlinks) and launched inside `/usr/bin/sandbox-exec` with `(deny network*)` — allowing outbound TCP **only** to Cloak’s ephemeral loopback HTTP CONNECT tunnel (`ShieldedWalletTunnel`).
- **Windows & Linux:** Verified by `verify_zcash_sidecar_pin` (constant-time SHA-256 + `symlink_metadata` check), spawned with `env_clear()`, and tied to host lifetime via `ProcessJobObject` (Windows) or `PR_SET_PDEATHSIG` (Linux).
- **Single-endpoint TLS allowlist:** The loopback tunnel allows `CONNECT` strictly to the single active `(host, port)` (`testnet.zec.rocks:443` default, `lightwalletd.testnet.electriccoin.co:9067` fallback, or a user-configured TLS endpoint on port `443`, `9067`, or `>= 1024`). Any other host or port receives `403 Forbidden`.
- **Single-worker ownership & auto-lock:** At most one SQLCipher worker may own the wallet database at any time. Changing Security Profile, switching networks, editing the endpoint, toggling Tor, sleeping the device, or remaining idle automatically bumps `sessionGeneration`, invalidates pending payment reviews, stops the worker, and clears sensitive clipboard contents.

#### Security Profile Matrix

| Cloak Security Profile | Zcash Network Access | Tor Policy | Direct Clearnet Opt-In |
| --- | --- | --- | --- |
| **Local only** | Hard-blocked (`offline`) — saved SQLCipher balances stay readable locally | N/A | Impossible |
| **Anon only** | Allowed | **Locked ON** (dedicated Unix-socket Tor, remote DNS, `IsolateSOCKSAuth`) | Disabled and ignored |
| **All modes** *(default)* | Allowed | **Default ON** (fail-closed if Tor cannot start; never silently downgrades) | Explicit opt-in toggle (`Direct · no Tor` amber pill) for troubleshooting |

---

### 3. Exact Arithmetic, 2-Step Review & Post-Broadcast Reconciliation

- **Integer zatoshis everywhere:** All parsing, formatting, and fee addition uses exact 64-bit unsigned integer zatoshis (`1 ZEC = 100,000,000 zatoshis`) with checked overflow (`ZcashZatoshis` in Swift, `parse_zatoshi_str` in Rust) — never IEEE-754 floats.
- **Session-bound reviews:** `PreparePayment` returns a `reviewId` bound to `(sessionGeneration, routeEpoch, network, amountZatoshis + feeZatoshis == totalZatoshis)`. Any route, endpoint, or lock change invalidates the review (`staleReview`).
- **Local-LLM memory coordination:** On macOS, `ZcashWalletEngine` invokes `beforeProving` on `SignAndPersist` to unload heavy local AI models before zero-knowledge proving allocates RAM.
- **Pre-broadcast durable journal (`SignAndPersist` → `Broadcast`):** Signed transactions are durably committed to the encrypted SQLCipher journal *before* a single byte hits the network.
- **`outcomeUnknown` reconciliation guard:** If network broadcast times out, drops, or returns an uncertain outcome after `SignAndPersist`, Cloak transitions to **Outcome unknown — reconcile**, preserves the persisted `txid`s across locks and restarts, and prompts you to run **Reconcile** before attempting another spend so you cannot accidentally double-spend.

---

### 4. Untrusted Encrypted Memos

Zcash shielded transactions can carry up to **512 UTF-8 bytes** of encrypted memo data. Because any sender can write arbitrary text into an incoming memo:

- Cloak renders memos strictly as **inert plain text** (`dir="auto"`, selectable text only — zero Markdown, zero HTML, zero clickable links).
- Incoming memos are **never** forwarded to Local Chat, Cloud AI, Local Context, or Connected Apps / MCP tools (preventing prompt-injection via dust/memo spam).

---

## Honest Privacy & Threat Model

### What Zcash Private Funds protects
- **On-chain confidentiality:** Shielded-only Unified Addresses hide recipient, sender, amount, and encrypted memo on the Zcash ledger; Cloak refuses transparent `t`-addresses for receiving and rejects transparent+memo payment requests.
- **Network metadata:** Default Tor routing (`ATYP = 0x03` remote DNS) hides your IP address from the configured `lightwalletd` / `Zaino` server.
- **At-rest confidentiality:** Seed and DB key are sealed in the OS vault (or explicit Linux passphrase), and all wallet history/notes sit inside encrypted SQLCipher storage.

### What it does NOT protect against
- **Global passive network adversaries:** Tor does not defend against an adversary observing both your ISP link and your `lightwalletd` server simultaneously.
- **External linkability:** Timing and amount patterns when acquiring or exiting ZEC via centralized exchanges or public faucets remain observable to those counterparties.
- **Compromised unlocked device:** If malware has active access to your unlocked desktop session, keys or spending approvals in RAM are at risk.
- **Unaudited beta status:** Mainnet remains locked until Phase 4 independent cryptographic security audit completes.

---

## Formal Verification & QA

- **Everystate TLA+ lifecycle model:** [`formal/models/ZcashWalletLifecycle.tla`](../formal/models/ZcashWalletLifecycle.tla) verifies `SingleSqlcipherWorker`, `BroadcastErrorPreservesOutcomeUnknown`, and `LockedNeverRevertsToReady` across normal runs, three planted-bug configs (`ZcashWalletUnsafeDualWorker.cfg`, `ZcashWalletUnsafeOutcomeDrop.cfg`, `ZcashWalletUnsafeLockRevert.cfg`), `EmergencyLockdownUnsafeZcashLeak.cfg`, and JSONL conformance traces (`zcash-wallet-valid.jsonl`, `zcash-wallet-outcome-drop-bug.jsonl`).
- **Automated unit & live real-binary QA:**
  - macOS Swift tests: [`app/Tests/CloakTests/ZcashWalletTests.swift`](../app/Tests/CloakTests/ZcashWalletTests.swift)
  - Windows/Linux Tauri Rust tests: [`windows/src-tauri/src/zcash_wallet.rs`](../windows/src-tauri/src/zcash_wallet.rs) & [`windows/src-tauri/src/zcash_vault.rs`](../windows/src-tauri/src/zcash_vault.rs)
  - Step-by-step live Testnet binary staging & QA instructions: [Zcash Testnet Beta QA Guide](zcash-testnet-qa.md)

---

## Troubleshooting

- **"Install the SHA-256-verified Zcash runtime pack (anon_funds_zcash) first":** Make sure Cloak is not in **Local only** mode, then click **Install over Tor** in **Settings → Private Funds Wallet → Zcash (ZEC)**.
- **"Cloak Zcash wallets require an independent 24-word BIP-39 seed":** Do not paste your 12-word EVM Private Funds phrase here; Zcash requires its own 24-word seed.
- **"Tor is required by default for Zcash":** Start Tor (or switch **Connections** out of **Local only**). Only enable the Direct clearnet opt-in temporarily when troubleshooting connectivity in **All modes**.
- **"Outcome unknown — reconcile":** Do not resend immediately. Click **Reconcile Pending** once online so Cloak checks whether the locally persisted transaction confirmed or expired.
- **Slow restore sync:** If you have your saved **birthday height**, enter it when restoring so the scanner starts at your wallet’s creation block instead of network activation.
