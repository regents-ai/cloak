Cloak v0.4.0 (Beta) hardens Cloak's local privacy, spending, and transport guarantees end-to-end across Chat, Connected Apps, and the CLI.

What's new in v0.4.0:
- Fail-Closed Neural PII & Explicit Degraded Mode: On-device Neural PII (`NewmeanPII`, 12.1 MB, SHA-256 verified) now distinguishes inspection errors or unloaded models from "nothing sensitive found." Cloud sends block by default (`503 neural_pii_unavailable` / Chat pre-send stop) unless you explicitly allow **Degraded (regex-only)** mode (per-turn or in Settings → Connected Apps), visibly tagged in Chat, Activity, and `X-Cloak-Privacy-Mode: degraded-regex-only`.
- SpendLedger Quarantine & Recovery: An unreadable or corrupted local spending ledger never resets into a fresh allowance. Cloak preserves the raw bytes in a `0o600` `.corrupt-*.json` quarantine backup, blocks paid requests (`503 spend_ledger_corrupted`) under Spend Guardrails, and provides explicit **Reveal Backup** and **Reset Ledger & Resume** controls.
- Authoritative Local Only Enforcement: `Local Only` Security Profile now gates VM/Tor starts inside `Supervisor` itself, closing CLI (`cloak start`), AppleScript, widget, and UI bypasses.
- Universal Privacy Shield & 100x+ Hot-Path Speedup: Reversible alias masking and the Secret Tripwire now cover all 4 Cloak Chat cloud rails, Connected Apps (`CloakDoor`), and the Guest Agent Box with zero-allocation pre-checks and `O(1)` streaming restoration.
- Strict Post-Quantum TLS Guard & Diagnostics: Added opt-in `require_pq` enforcement in `cloak-near` (TLS 1.3 pinned, fails closed before sending prompt/key bytes if hybrid `X25519MLKEM768` is not negotiated) plus the `cloak crypto-status [--json]` CLI diagnostic command.
- Arc Mainnet (`chainID: 5042`), Circle CCTP V2 / Gateway, & `.cloakvault` Recovery: Self-custodial Arc wallet + crash-safe multi-pending bridge recovery, portable password-encrypted `.cloakvault` wallet backup/restore (600k PBKDF2-HMAC-SHA512 + ChaChaPoly, `0o600`), and M5/M5 Max hardware right-sizing.

Beta & Wallet Security Notice: Cloak v0.4 is beta software and has not yet been independently audited. Keep wallet balances small, back up keys with `.cloakvault` or withdraw funds before wiping or switching Macs (keys never sync to iCloud), and note the 30-day protocol limit on untouched zkAPI deposits. Read the full Wallet Security & Recovery guide at regents.sh/docs/cloak/wallets.

Full changelog: github.com/regents-ai/cloak/releases · Feedback: regents.sh/patchbay/cloak · @regents_sh on X
