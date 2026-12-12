# Cloak Wallet Security, Recovery & 30-Day zkAPI Limit

**Mac 0.10.10 (919).** Taskmarket checks the returned task ID before preparing a workspace through the CLI. Creating a workspace saves local files. It does not claim the task or authorize a payment.

**Mac 0.10.9 Beta (878).** IMD and POIDH lookups are public reads. Drafting a review in Chat does not authorize any transaction. Arkhai SCM compares quotes locally and cannot reserve capacity.

> **Beta software** — Mac Stable and Beta 0.10.10 (919), Homebrew 0.10.8 (774), Windows and Linux 0.10.7-beta.1. Cloak is public beta software and has not yet undergone an independent third-party security audit. Treat Cloak wallets as **small working balances only** (e.g., $5–$20), not long-term storage.

Cloak never requires a Regents account and never holds custody of your keys or funds. Every crypto payment rail in Cloak generates a local key on your device, isolated per rail, and **never synced to iCloud** (or cloud backup).

## How Cloak stores each wallet

| Mode & Rail | Asset & Chain | Where the key lives | Backup / Export |
| --- | --- | --- | --- |
| **Private Cloud · Venice** | `USDC` on **Base** | Device-only OS Keychain / DPAPI (`kSecAttrAccessibleWhenUnlockedThisDeviceOnly`, zero iCloud sync) | **Export Private Key…** or encrypted `.cloakvault` backup (Touch ID / OS password) |
| **Private Cloud · Boundless** | `USDC.e` on **Tempo** | Separate device-only Keychain / DPAPI item (isolated from Venice) | **Export Private Key…** or `.cloakvault` backup (close active MPP channels first) |
| **Private Cloud · Surplus (`@AskSurplus`)** | `USDC` on **Base** (`x402` / bounded Permit2 `upto`) | Separate device-only Base wallet (offline create/import supported in `0.10.4`) or Surplus API key | **Export Private Key…** / `.cloakvault` / revoke Permit2 allowance before wiping |
| **Private Cloud · OpenGradient (`$OPG`)** | `$OPG` on **Base** (`Permit2 x402`) | Separate device-only Base wallet (`WalletKind::OpenGradient`) | **Export Private Key…** or `.cloakvault` backup |
| **Work · Taskmarket** | `USDC` on **Base Mainnet (`8453`, default)** / Sepolia / Tempo | Dedicated `wallet.seal` vault sealed in OS Keychain / DPAPI / `oo7` (`dedicatedTaskmarketWallet`, non-destructive creation; agents have zero key access) | **`.cloakvault`** encrypted backup |
| **Arc Bridge Wallet** | `USDC` on **Arc** (Circle CCTP V2 / Relay.link) | Separate device-only Keychain / DPAPI item | **Export Private Key…** or `.cloakvault` backup |
| **Anon Inference (`zkAPI`)** | `ETH` on **Ethereum Mainnet** | Local LUKS2-encrypted payment disk (`~/Library/Application Support/Regents Cloak/pay/disk.img`) sealed by a device-only Keychain key | No standalone seed export — withdraw active deposits and use **Transfer…** to move ETH out to an external wallet |
| **Cloak Private Funds · EVM *(beta)*** | `ETH`, `USDC` (`ppUSDC`), `USDT` (`ppUSDT`) on **Base / Ethereum / Sepolia** (Privacy Pools v2) | Local 12-word BIP-39 phrase in macOS Keychain (or USB Ledger/Trezor signature derivation); local state encrypted on disk with CSW2 AEAD (`0600`, opaque HMAC filename); copied secrets auto-clear clipboard after 30s (`currentHostOnly`) | Write down your 12-word BIP-39 phrase offline; full RAILGUN flows & PQ prototypes remain dev-gated (`-DCLOAK_SHIELDED_WALLET_DEV`) |
| **Cloak Private Funds · Zcash *(Testnet Beta)*** | `ZEC` on **Zcash Testnet** (Mainnet compile-time locked until Phase 4 audit) | Isolated 24-word BIP-39 / ZIP-32 seed + separate 32-byte SQLCipher DB key in OS Keychain (`sh.regents.cloak.zcash-wallet.<network>`) / Windows DPAPI / Linux Secret Service or explicit ≥12-char passphrase (never `LocalKeyFile`); SQLCipher-encrypted DB; Tor-first routing | Write down your **24-word** Zcash phrase + **birthday height** offline, or export an encrypted `.cloakzcash` backup (macOS). Existing 12-word EVM phrases and `.cloakvault` v1 backups never cover Zcash. See [Zcash Wallet Guide](zcash-wallet.md) |
| **NEAR AI** | NEAR AI Cloud API key | Device-only OS Keychain / DPAPI | Managed in your [NEAR AI Cloud](https://cloud.near.ai) dashboard |

> **Cloak Private Funds honesty & validation status (`v0.10.8 Beta`):** Privacy Pools v2 is available across macOS, Windows, and Linux behind a local Beta Terms gate and the on-demand Apple-notarized `anon_funds_ppv2` Runtime Pack (with inline install/update inside the Deposit/Withdraw/Transfer sheet, per-tx rotating Tor circuits, bulk-only ASP firewall, `SM-1`–`SM-7` anti-footgun guardrails, per-feed Chainlink `1h ETH/USD` & `24h USDC/USD` heartbeats, and 13 Lean 4 `CloakPPv2` theorems), alongside Zcash Testnet Beta delivered via the Apple-notarized on-demand `anon_funds_zcash` runtime pack with strict `.stalePin` creation guards and inline modal installation over Tor. User-initiated macOS wallet signing passes through `LAContext` (`OwnerAuth.authenticateForSigning`), `guest/sender` zeroizes keys and authenticates per-session IPC with a 256-bit `CLOAK_SENDER_AUTH_TOKEN` + peer UID checks, Unix `SecretStore` master keys live in macOS Keychain or Linux Freedesktop Secret Service, and exported recovery key material is zeroized with `memset_s`. Full RAILGUN flows, `cloak-wallet-testchain`, and experimental PQ-Frames / LeanPCS / EIP-8182 prototypes remain strictly dev-gated (`0` symbols in production `Cloak.app`). Live funded Sepolia/Base dry runs, physical USB Ledger/Trezor checks, and an independent third-party security audit are still pending — keep any beta test balances small.
>
> **Important — 2-Step "Deposit into Private Funds" Flow:** Moving funds from **Work** (Darkbloom / Taskmarket) or **Cloud** wallets into **Private Funds** is a **two-step process**: **Step 1 of 2 (Public transfer)** sends funds to an isolated staging address, and **Step 2 of 2 (Shield into pool — required for privacy)** deposits them into Privacy Pools v2 or RAILGUN. Never stop after Step 1 assuming your funds are already shielded.

## Portable `.cloakvault` & `.cloakzcash` Recovery

- **`.cloakvault` v1 (EVM operating wallets only):** Exports and imports self-custodial EVM keys (`venice`, `tempo`, `arc`) as an owner-only (`0600`) file encrypted with **PBKDF2-HMAC-SHA512 (600,000 rounds)** + **ChaCha20-Poly1305** with versioned AAD (byte-for-byte interoperable between macOS, Windows, and Linux). `.cloakvault` files never include chats, prompts, API keys, spend history, EVM shielded seeds, or Zcash seeds.
- **`.cloakzcash` v1 (Zcash Private Funds only):** Zcash uses an isolated **24-word ZIP-32 seed** plus **birthday height** and `use_qsk` metadata, exported separately as an owner-only encrypted `.cloakzcash` backup (macOS) with a ≥12-character passphrase. See [Zcash Private Funds Wallet](zcash-wallet.md) for restore and reconciliation rules.

## What happens if you do not have a backup (Failure modes)

Because Regents never sees or backs up your keys, **loss of local key material is permanent and unrecoverable**:

1. **Wiping your OS, erasing the disk, or losing/breaking your machine**
   - **Without a backup:** Any ETH left in your zkAPI wallet, any active zkAPI deposit, any unbacked-up Cloak Private Funds notes/seed, any Base `USDC` in your Venice/Surplus wallet, and any Tempo `USDC.e` in your Boundless wallet or open MPP channel are **permanently lost**.
   - **With a backup:** Importing your exported hex private key or `.cloakvault` recovers Venice/Boundless/Arc EVM balances, your 12-word BIP-39 phrase recovers EVM Private Funds keys, and your isolated 24-word Zcash phrase (+ birthday height) or `.cloakzcash` backup recovers Zcash Private Funds. For zkAPI, withdraw your active deposit and transfer ETH out *before* wiping or switching machines.
2. **Deleting Keychain items or `~/Library/Application Support/Regents Cloak/`**
   - Removing `Cloak.app` from `/Applications` and reinstalling or updating Cloak **keeps** your wallets and chats intact.
   - Manually wiping Cloak's OS Keychain/DPAPI entries or Application Support folder destroys the local keys and encrypted zkAPI payment disk — any remaining funds are **permanently lost** unless backed up or withdrawn first.
3. **Sending the wrong asset or wrong network**
   - Each funding address expects **one exact asset on one exact chain** (e.g., Venice: Base `USDC`, Boundless: Tempo `USDC.e`, zkAPI: Ethereum Mainnet `ETH`). Mis-sent assets on zkAPI cannot be recovered because zkAPI has no seed export.
4. **Unclosed Boundless MPP channels**
   - Always click **Close** (instant cooperative refund) or **Withdraw** (unilateral 15-minute close) before switching machines.
5. **Irreversible on-chain transactions**
   - Mainnet/Base transfers, deposits, `x402` top-ups, and MPP channel deposits are irreversible on-chain transactions. Double-check addresses, networks, and gas fees before confirming.

## The 30-day protocol limit on untouched zkAPI deposits

In **Anon Inference** mode, funding is a **two-step** flow:

1. **ETH Wallet:** ETH sits in your local Cloak wallet under your control until you deposit or transfer it out.
2. **Deposit:** Moving ETH into your active zkAPI deposit locks that ETH in the Open Anonymity / zkAPI protocol vault for up to **30 days**. **One deposit funds many turns** — on every turn, Cloak proves deposit ownership in zero knowledge and mints a fresh one-time provider API key, then settles actual token cost against your deposit balance. Only one deposit can be active at a time.

**Important protocol rule — 30-day expiry & withdrawal gas:**
- Unused ETH in an active zkAPI deposit can be withdrawn back to your local ETH wallet **at any time within 30 days**. Keep a small ETH buffer outside the deposit to cover Ethereum Mainnet withdrawal gas.
- **After 30 days, an untouched zkAPI deposit expires at the protocol layer** and the zkAPI service operator can claim the remaining deposit, spent or not.
- Cloak helps protect against accidental expiry via expiry countdown badges, local OS notifications (**days 20, 25, and 28**, including `systemd --user` timers on Linux), and an **Auto-withdraw 3 days before expiry** toggle.
- **Important limitation:** Auto-withdraw and expiry reminders can only fire while **your machine is awake and Cloak is running**. If your machine is off, asleep, wiped, or Cloak is paused past day 30, auto-withdraw will not run.

## Best practices for Beta

- **Start small:** Fund `$5–$10` at a time (`$5` unlocks up to Tier 25 models in zkAPI; `$5` is the Venice `x402` minimum top-up).
- **Back up keys immediately:** Export your `.cloakvault` / private keys (and write down your 12-word Cloak Private Funds phrase offline) — never paste private keys or recovery phrases into any chat.
- **Withdraw before wiping or switching machines:** Withdraw active zkAPI deposits and sweep ETH, close Boundless MPP channels, and sweep/back up Venice/Surplus/Arc/Private Funds keys.
- **Check gas before small Mainnet deposits:** Always review the exact ETH fee and dollar total on the quote screen before confirming.
