Cloak v0.6.4 (Beta) adds built-in support for **Inkling 2 Mini Cyber** (`IQ4_NL` & `Q6_K` GGUF + `mmproj-F16` vision) for local cybersecurity and CTI workflows, replaces the Unified Private Balance hero card with a clear **`Total: $X.XX`** + per-chain balance breakdown (**Arc**, **Base**, **Tempo**, **Ethereum**), and renames the bridge UI to **Bridge to other chains**.

What's new in v0.6.4:
- Inkling 2 Mini Cyber GGUF + Vision (`reference/models.json`, `LocalModelCatalog.swift`): Added pinned, SHA-256 verified **Inkling 2 Mini Cyber** (`IQ4_NL` 18.3 GB and `Q6_K` 25.3 GB, Apache-2.0) paired with `mmproj-F16` vision under opt-in **More models…** (`Cybersecurity & CTI`), running natively on Cloak's `llama.cpp b12858 + libmtmd` local worker.
- Per-Chain Wallet Balances (`UnifiedBalanceSummary.swift`, `UnifiedBalanceCard.swift`): Replaced the "Unified Private Balance" card (`NEAR AI Ready` pill / "Spendable across N providers" subtitle) in both **Settings → Wallets** and **Funds → Overview** with a direct **`Total: $X.XX`** header and individual rows for **Arc** (`USDC`), **Base** (`USDC · Venice`), **Tempo** (`USDC.e · Boundless`), and **Ethereum** (`ETH · zkAPI`) showing exact amounts and wallet/deposit/credit splits.
- Clearer Bridge Naming (`CrossRailBridgeSheet.swift`, `SettingsView.swift`, `WalletView.swift`): Renamed **Cross-Rail Bridge** and **Bridge Across Rails…** to **Bridge to other chains** (`Recent Bridge Transfers`).

Beta & Wallet Security Notice: Cloak v0.6 is beta software and has not yet been independently audited. Keep wallet balances small, back up keys with `.cloakvault` or withdraw funds before wiping or switching Macs (keys never sync to iCloud), and note the 30-day protocol limit on untouched zkAPI deposits. Read the full Wallet Security & Recovery guide at regents.sh/docs/cloak/wallets.

Full changelog: github.com/regents-ai/cloak/releases · Feedback: regents.sh/patchbay/cloak · @regents_sh on X
