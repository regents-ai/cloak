Cloak v0.5.3 (Beta) brings built-in Qwen 3.8 Flash Next (best local coding model for 64 GB+ and 128 GB+ Macs), a new sandboxed nanoattention v0.3.4 Metal engine for Inkling 2 Mini, Darkbloom Earn in-use vs. idle compute/RAM caps, and equal Private Cloud partner navigation.

What's new in v0.5.3:
- Qwen 3.8 Flash Next (Best Local Coding Model): Added 1-click SHA-256-pinned `JANG_2L` (≥64 GB Macs, ~48 GB resident RAM via SSD-streamed n-gram table) and `JANG_4M` (≥128 GB Macs, ~73 GB resident RAM) on `cloak-worker-vmlx` with native Photos Q&A, CloakDoor tool calling, bundled native MTP, and a prominent **Best local coding model** badge in Settings and Chat.
- Built-in `nanoattention v0.3.4` Engine for Inkling 2 Mini: Added a sandboxed Zig + Metal worker (`cloak-worker-nano`) for **Inkling 2 Mini (Full Quality + Vision · DFlash 2)** on ≥32 GB Macs — delivering Single-Sync DFlash 2 speed, native Metal Photos Q&A, persistent KV prefix reuse, and CloakDoor tools under Cloak's safe `batch=256` preset.
- Darkbloom Earn & Compute/RAM Limits: Renamed **Serve while idle** to **Darkbloom Earn** (*"Serve inference from your machine and earn."*) with live macOS idle sensing and separate compute and RAM caps for **While in use** vs. **When idle**.
- Private Cloud Partner Parity: Replaced the standalone NEAR tab with **Private Cloud**, giving **Boundless**, **NEAR AI**, **Venice**, and **zkAPI** four equal alphabetical tabs across **Settings → Private Cloud**, **Wallets**, **Funds**, and Chat's **Run on** picker.
- Offline TLA+ Verification Workbench (`Everystate 0.4.4`): Bundled the statically-linked `linux-arm64` `everystate` TLA+ model checker and `formal-verification` skill inside the sealed Pi microVM alongside bounded TLA+ state-machine and trace-conformance checks (`formal/`).

Beta & Wallet Security Notice: Cloak v0.5 is beta software and has not yet been independently audited. Keep wallet balances small, back up keys with `.cloakvault` or withdraw funds before wiping or switching Macs (keys never sync to iCloud), and note the 30-day protocol limit on untouched zkAPI deposits. Read the full Wallet Security & Recovery guide at regents.sh/docs/cloak/wallets.

Full changelog: github.com/regents-ai/cloak/releases · Feedback: regents.sh/patchbay/cloak · @regents_sh on X
