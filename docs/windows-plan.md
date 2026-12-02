# Regents Cloak for Windows — 1:1 Architecture Plan & Phase-1 Contract

> **Target baseline:** 1:1 feature, security, and wire-format parity with **Regents Cloak `v0.6.3` (Beta)** on macOS.  
> **Architecture:** Shared Rust core workspace under `core/` (`cloak-core`, `cloak-door`, `cloak-cli`) + native **Tauri v2** Windows 11 shell under `windows/`, directly reusing Cloak's cross-platform Rust/Go/C++ engines (`guest/near`, `guest/sender`, `guest/pay`, `guest/runner`, `llama-worker`, `NewmeanPII`, bundled `tor.exe`).

---

## 1. Reuse & 1:1 Equivalency Matrix

| Subsystem | macOS (`v0.6.3`) | Windows 11 1:1 Target | Phase |
| :--- | :--- | :--- | :---: |
| Local AI engines | `vmlx-swift`, `nanoattention`, `llama.cpp b12858` + `libmtmd` | `llama-worker` (`llama.cpp b12858` + `libmtmd` vision) compiled with **CUDA + Vulkan + CPU** + `127.0.0.1` auto-discovery (Ollama, LM Studio, Jan, `llama-server`) | Phase 1 |
| Worker sandboxing | Apple App Sandbox | Windows **AppContainer + Restricted Token + Job Object** (`KILL_ON_JOB_CLOSE`, zero network, read-only models dir) | Phase 4 |
| Secret storage & ACLs | macOS Keychain (`ThisDeviceOnly`) + `0700`/`0600` | Windows **DPAPI** (`CryptProtectData`, current-user scope) + owner-only **Windows DACL** (`SetNamedSecurityInfoW`) | Phase 1 |
| CloakDoor & Firewall | Swift `CloakDoor` (`127.0.0.1:8742`), `PrivacyShield`, `NewmeanPII`, `FirewallLevel`, `SpendGuard`, `MCPPrivacyProxy`, `ScrubEngine` | Rust `core/crates/cloak-core` + `core/crates/cloak-door` + `core/crates/cloak-cli` (`cloak.exe`) | Phase 1 |
| Coding agent 1-click wiring | 12 tools (`LocalToolDetector` + `AgentAutoWirer`) | Same 12 tools on Windows (`%USERPROFILE%`, PowerShell `.ps1` / `.cmd` env profiles) **+ WSL2 detection** | Phase 1 |
| Portable wallet recovery | `.cloakvault` (PBKDF2-HMAC-SHA512 600k + ChaChaPoly + versioned AAD) | **Byte-for-byte identical** `.cloakvault` format in `cloak-core` (interoperable Mac ↔ Windows) | Phase 1–2 |
| Wallets & bridging | Arc + Circle Gateway/CCTP V2 + Relay.link 12-pair bridge (`guest/sender`) | Reuses `guest/sender` Rust binary natively on Windows | Phase 2 |
| Local RAG, OCR & Voice | SQLite FTS5 + `NLEmbedding` + `FSEvents` + `Vision` + `SpeechAnalyzer` | SQLite FTS5 + Obsidian frontmatter/`[[wikilink]]` + `ReadDirectoryChangesW` + `Windows.Media.Ocr` + `PDFium` + `whisper.cpp` | Phase 2 |
| Sealed NIC-less Linux VM | `Virtualization.framework` + `vsock` (`8012/8020/8021/8030/8742/9050`) | Windows **HCS / Hyper-V** booting `x86_64` NIC-less Linux guest (`Image` + `initrd.gz` with Zig `fx`/Pi + LUKS2 `payment-disk.img`) over **`AF_HYPERV`** sockets | Phase 3 |
| Signing, updates & install | Developer ID + Sparkle 2 + `ML-DSA-65` + Homebrew | Azure Trusted Signing / EV Authenticode + Tauri Updater / Velopack (Ed25519 + Rust FIPS 204 `ML-DSA-65`) + WinGet | Phase 4 |
| Darkbloom Earn | `io.darkbloom.provider` (macOS 27+ Apple Silicon only) | Hidden on Windows until a signed Windows/CUDA provider exists | Upstream |

---

## 2. Phase-1 Workspace Layout (Disjoint Ownership)

```text
core/                                # Owned by cloak-rust-core
├── Cargo.toml                       # Rust workspace (edition 2024 / MSRV 1.85+)
└── crates/
    ├── cloak-core/                  # Pure Rust core: SecurityProfile, FirewallLevel, PrivacyShield,
    │                                # MCPPrivacyProxy, ScrubEngine, SpendGuard, Vault (.cloakvault),
    │                                # Storage (DPAPI/DACL on Windows, 0700/0600 on Unix), Agents (12 tools)
    ├── cloak-door/                  # Async localhost-only (127.0.0.1:8742) Anthropic + OpenAI gateway
    └── cloak-cli/                   # `cloak` / `cloak.exe` CLI (status, serve, scrub, mcp-proxy, agents)

windows/                             # Owned by cloak-tauri-shell
├── package.json                     # React 19 + TypeScript + Vite + Tailwind CSS v4 + @tauri-apps/api v2
├── src/                             # Windows 11 Mica desktop UI (3-rule General, 3-card Apps & Firewall,
│                                    # Chat, Local Models, Private Cloud, Quick Bar, Tripwire HUD)
└── src-tauri/
    ├── Cargo.toml                   # Tauri v2 crate (compiles cleanly on both Windows and macOS dev hosts)
    ├── tauri.conf.json              # Multi-window (main, quickbar, tripwire), CSP, sidecars, bundle config
    ├── capabilities/default.json    # Strict least-privilege Tauri v2 permissions
    └── src/
        ├── main.rs                  # Thin passthrough with windows_subsystem = "windows"
        ├── lib.rs                   # All commands, tray, Alt+Space global shortcut, state management
        └── contract.rs              # Shared IPC DTOs matching Section 3 below
```

---

## 3. Shared Phase-1 IPC & JSON Contract (`core/` ↔ `windows/`)

All JSON uses `camelCase` field names and exact raw values matching macOS `v0.6.3`:

### Canonical Enums
- **`SecurityProfile`** (raw strings): `"localOnly"` (*Local PC only* on Windows / *Local Mac only* on macOS), `"anonCloud"` (*zkAPI only*), `"privateCloud"` (*Cloud allowed*).
- **`FirewallPreset`**: `"standard"`, `"strict"`, `"paranoid"`.
- **`FirewallLevel`**: `"standard"`, `"strict"`, `"paranoid"`, `"custom"`.
- **`FirewallRewriteMode`**: `"review"`, `"automatic"`, `"off"`.
- **`DoorRoute`**: `"local"`, `"near"`, `"venice"`, `"tempo"`, `"zkapi"`.

### Tauri v2 IPC Commands (`invoke(...)`)
1. `get_app_state() -> AppStateSnapshot`
   - `securityProfile`, `firewallLevel`, `firewallSnapshot`, `firewallCustomHighlights: string[]`, `doorPort: number`, `doorRunning: boolean`, `doorPaused: boolean`, `defaultRoute: DoorRoute`, `defaultModel: string`, `smartAutoFailover: boolean`, `privateWords: string`, `spendSnapshot: SpendSnapshot`, `spendPolicy: SpendPolicyDto`, `platform: "windows" | "macos" | "linux"`.
2. `set_security_profile(profile: SecurityProfile) -> AppStateSnapshot`
3. `apply_firewall_preset(preset: FirewallPreset) -> AppStateSnapshot`
4. `update_firewall_rule(patch: FirewallRulePatch) -> AppStateSnapshot`
5. `update_spend_policy(patch: SpendPolicyPatch) -> AppStateSnapshot`
6. `set_door_paused(paused: boolean) -> AppStateSnapshot`
7. `set_default_route(route: DoorRoute, model?: string, smartAutoFailover?: boolean) -> AppStateSnapshot`
8. `detect_coding_tools() -> DetectedCodingTool[]` (`id`, `name`, `path`, `wired`, `wsl`: boolean)
9. `wire_coding_tool(toolId: string) -> WireOutcome` (`toolId`, `toolName`, `mode`, `configPath`, `summary`, `launchHint`)
10. `unwire_coding_tool(toolId: string) -> boolean`
11. `test_door_connection() -> DoorConnectionCheck` (`ok`, `statusCode`, `latencyMs`, `summary`)
12. `list_connected_apps() -> ConnectedAppDto[]`
13. `create_connected_app(name: string) -> CreatedAppResponse` (`app`, `oneTimeApiKey`)
14. `remove_connected_app(appId: string) -> boolean`
15. `list_recent_activity() -> ActivityEntryDto[]` (redacted "What Cloak blocked or sent" receipts)
16. `scrub_preview(text: string, maskEntities: boolean) -> ScrubPreviewResult` (`scrubbed`, `secretCount`, `secretKinds`, `entityCount`)
17. `send_chat_turn(request: ChatTurnRequest) -> ChatTurnResponse` (supports `local` / `near` / `venice` with Privacy Shield pre-check)
18. `toggle_quick_bar() -> ()` / `preview_tripwire_hud() -> ()`

### Fail-Closed Invariants (Identical to macOS `v0.6.3`)
- `CloakDoor` binds strictly to `127.0.0.1:<port>` and rejects cross-site browser `Origin` / `Sec-Fetch-Site`.
- `SecurityProfile` is enforced fail-closed (`HTTP 403 security_profile_blocked`) before rewriter, payment, or upstream calls.
- `FirewallPreset::Paranoid` tightens `privateCloud` → `anonCloud` and **never** widens `localOnly`. `Standard` and `Strict` **never** widen `SecurityProfile`.
- `PrivacyShield` never logs, persists, or restores raw secret values, and never rehydrates aliases inside `tool_calls` arguments.
- `SpendGuard` quarantines corrupted spend ledgers fail-closed (`HTTP 503 spend_ledger_corrupted`) rather than resetting remaining budget.
- `.cloakvault` uses PBKDF2-HMAC-SHA512 (600,000 rounds) + ChaCha20-Poly1305 with exact versioned AAD matching `WalletRecoveryVault.swift`.
