Cloak v0.3.1 (Beta) is a quick live-UI polish and reliability patch for v0.3.0.

What's fixed in v0.3.1:
- Settings → Wallets: Fixed an inline layout issue where opening Wallets before accepting Wallet Terms inflated the split view off-screen and left the Settings window blank.
- Settings Sidebar & General: Fixed the Settings sidebar column width on macOS 27 so pane names (NEAR AI Gateway, Connected Apps, Inference Serving, Local Models, Local Access) no longer truncate with ellipses, and gave Software Updates its own section header in General.
- Chat Empty States & Guarantees: Smart Private Router presets in Token Inference and zkAPI Anon Inference no longer highlight Fast / NEAR TEE when another cloud rail is active, and NEAR AI Gateway's sidebar Active Guarantees now lists Hardware TEE verification before the first send.
- Credits & Open Source: Shortened the NEAR AI & Dstack row title so all four links fit cleanly on one line without truncation.

Beta & Wallet Security Notice: Cloak v0.3 is beta software and has not yet been independently audited. Keep wallet balances small, back up or withdraw funds before wiping or switching Macs (keys never sync to iCloud), and note the 30-day protocol limit on untouched zkAPI deposits. Read the full Wallet Security & Recovery guide at regents.sh/docs/cloak/wallets.

Full changelog: github.com/regents-ai/cloak/releases · Feedback: regents.sh/patchbay/cloak · @regents_sh on X
