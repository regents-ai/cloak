Cloak v0.6.2 (Beta) adds Ora Computing's ultra-compact Inkling 2 Mini GGUFs with local multimodal vision (`libmtmd` / Photos Q&A) on `llama.cpp b12858`, an event-driven background QoS guardrail monitor for Darkbloom Earn (battery, Low Power Mode, thermal pressure, and quiet hours even when Settings is closed), and unified Security Profile terminology across the app.

What's new in v0.6.2:
- Ora Inkling 2 Mini GGUFs + Local Vision (`libmtmd` / Photos Q&A): Upgraded `llama.cpp` to `b12858`, added Ora Computing's compressed 26B MoE Inkling 2 Mini GGUFs (8.4 GB at 2.6 bpw / 97.9% accuracy and 7.8 GB at 2.4 bpw / 96.3% accuracy), and wired `libmtmd` multimodal vision projection (`mmproj`) in `llama-worker` so images and screenshots work locally with Ora GGUFs too.
- Event-Driven Background QoS Monitor for Darkbloom Earn: Cloak now watches IOKit power-source changes (`IOPSNotificationCreateRunLoopSource`), macOS Low Power Mode, `ProcessInfo.thermalState`, display/system wake, and exact quiet-hours boundaries in the background — keeping battery, thermal, and quiet-hours guardrails active with zero polling loops even after closing Settings.
- Unified Security Profile Naming & Homebrew Distribution: Aligned Security Profile labels across Settings and Chat (`Local Mac only`, `zkAPI only`, `Cloud allowed`) and published the official Homebrew Cask (`brew install --cask regents-ai/tap/regents-cloak`).

Beta & Wallet Security Notice: Cloak v0.6 is beta software and has not yet been independently audited. Keep wallet balances small, back up keys with `.cloakvault` or withdraw funds before wiping or switching Macs (keys never sync to iCloud), and note the 30-day protocol limit on untouched zkAPI deposits. Read the full Wallet Security & Recovery guide at regents.sh/docs/cloak/wallets.

Full changelog: github.com/regents-ai/cloak/releases · Feedback: regents.sh/patchbay/cloak · @regents_sh on X
