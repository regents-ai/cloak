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
| Local RAG, OCR & Voice | SQLite FTS5 + `NLEmbedding` + `FSEvents` + `Vision` + `SpeechAnalyzer` | SQLite FTS5 + Obsidian frontmatter/`[[wikilink]]` + `ReadDirectoryChangesW` + `Windows.Media.Ocr` + `PDFium` + `System.Speech` | Phase 2 |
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
   - `securityProfile`, `firewallLevel`, `firewallSnapshot`, `firewallCustomHighlights: string[]`, `doorPort: number`, `doorRunning: boolean`, `doorPaused: boolean`, `defaultRoute: DoorRoute`, `defaultModel: string`, `smartAutoFailover: boolean`, `chatModels: { near?: string, venice?: string, tempo?: string, zkapi?: string }` (the model last picked in Chat for each cloud provider), `privateWords: string`, `localVoiceAutoSpeak: boolean`, `welcomed: boolean`, `spendSnapshot: SpendSnapshot`, `spendPolicy: SpendPolicyDto`, `platform: "windows" | "macos" | "linux"`.
2. `set_security_profile(profile: SecurityProfile) -> AppStateSnapshot`
3. `apply_firewall_preset(preset: FirewallPreset) -> AppStateSnapshot`
4. `update_firewall_rule(patch: FirewallRulePatch) -> AppStateSnapshot`
5. `update_spend_policy(patch: SpendPolicyPatch) -> AppStateSnapshot`
6. `set_door_paused(paused: boolean) -> AppStateSnapshot`
7. `set_default_route(route: DoorRoute, smartAutoFailover?: boolean) -> AppStateSnapshot`
8. `detect_coding_tools() -> DetectedCodingTool[]` (`id`, `name`, `path`, `wired`, `wsl`: boolean)
9. `wire_coding_tool(toolId: string) -> WireOutcome` (`toolId`, `toolName`, `mode`, `configPath`, `summary`, `launchHint`)
10. `unwire_coding_tool(toolId: string) -> boolean`
11. `test_door_connection() -> DoorConnectionCheck` (`ok`, `statusCode`, `latencyMs`, `summary`)
12. `list_connected_apps() -> ConnectedAppDto[]`
13. `create_connected_app(name: string) -> CreatedAppResponse` (`app`, `oneTimeApiKey`)
14. `remove_connected_app(appId: string) -> boolean`
15. `list_recent_activity() -> ActivityEntryDto[]` (redacted "What Cloak blocked or sent" receipts)
16. `scrub_preview(text: string, maskEntities: boolean) -> ScrubPreviewResult` (`scrubbed`, `secretCount`, `secretKinds`, `entityCount`)
17. `send_chat_turn(request: ChatTurnRequest, onReply: Channel<string>) -> ChatTurnResponse` (supports `local` / `near` / `venice` with Privacy Shield pre-check; emits `cloak://chat-outgoing` with the turn's `SentRequestDto` just before a cloud request goes to its provider. Local AI and Direct Venice ask with `"stream": true` and send each new piece of reply text on `onReply` as it arrives; NEAR, Boundless and zkAPI ask with `"stream": false` and send nothing on it. Venice's pieces are restored with `cloak_core::StreamingUnscrubber`, which holds back a piece that ends inside a masked name until the name is whole, so `onReply` never carries a raw or half-restored placeholder; the response's `reply` is restored from the whole text. Every check that runs before a turn is sent runs before the request opens, as before. The response is the turn's whole result, which replaces the pieces on screen. Until it returns, `stop_chat_turn` (command 65) with the same `turnId` stops the turn)
18. `toggle_quick_bar() -> ()` / `preview_tripwire_hud() -> ()`

### Fail-Closed Invariants (Identical to macOS `v0.6.3`)
- `CloakDoor` binds strictly to `127.0.0.1:<port>` and rejects cross-site browser `Origin` / `Sec-Fetch-Site`.
- `SecurityProfile` is enforced fail-closed (`HTTP 403 security_profile_blocked`) before rewriter, payment, or upstream calls.
- `FirewallPreset::Paranoid` tightens `privateCloud` → `anonCloud` and **never** widens `localOnly`. `Standard` and `Strict` **never** widen `SecurityProfile`.
- `PrivacyShield` never logs, persists, or restores raw secret values, and never rehydrates aliases inside `tool_calls` arguments.
- `SpendGuard` quarantines corrupted spend ledgers fail-closed (`HTTP 503 spend_ledger_corrupted`) rather than resetting remaining budget.
- `.cloakvault` uses PBKDF2-HMAC-SHA512 (600,000 rounds) + ChaCha20-Poly1305 with exact versioned AAD matching `WalletRecoveryVault.swift`.

---

## 4. Phase-2 Architecture & IPC Contract (Live Cloud Rails, Local Folder RAG, Portable `.cloakvault`)

Phase 2 wires real execution into every non-Hyper-V subsystem on Windows 11 while preserving macOS `v0.6.3` wire compatibility and fail-closed guarantees:

### New Shared Rust Modules (`core/`)
1. **`cloak-core::rag`** — SQLite FTS5 (`rusqlite` bundled) + Obsidian YAML frontmatter (`title`, `tags`, `aliases`), inline `#tags`, `[[wikilink]]` parser, line-cited (`L12-L48`) chunking, BM25 ranking, secret-file exclusion (`.env`, `*.pem`, `*.key`, `id_rsa`, `.git`, `node_modules`, `target`), and live cross-platform folder watcher (`notify`: `ReadDirectoryChangesW` on Windows, `FSEvents` on macOS).
2. **`cloak-core::credentials`** — Encrypted at-rest provider credential & self-custodial EVM wallet store backed by `SecretStore` (Windows DPAPI / Unix AEAD). Generates real secp256k1 EVM keypairs (`k256` + `tiny-keccak` Keccak-256 checksummed addresses) and seals/opens portable `.cloakvault` files interoperable Mac ↔ Windows. Plaintext API keys and wallet private keys NEVER appear in `config.json`, logs, or IPC read DTOs.
3. **`cloak-door::cloud`** — Real `CompositeUpstreamAdapter` shared by both `CloakDoor` (`127.0.0.1:8742`) and in-app Chat:
   - `DoorRoute::Local` → `LocalLoopbackClient` + live `discover_loopback_servers` (`127.0.0.1` only: Ollama, LM Studio, `llama-server`, Splash, Jan)
   - `DoorRoute::Near` → Live `cloak-near` subprocess helper (`models`, `check`, `ask` with E2EE v4 + Intel TDX / GPU attestation + Ed25519 signature verification; supports Direct + Windows `tor_tcp` `127.0.0.1:<port>`)
   - `DoorRoute::Venice` → Live Direct Venice HTTPS / Tor (`socks5h://127.0.0.1:<port>`) client (`https://api.venice.ai/api/v1/models` and `/chat/completions`, strict header allowlist, zero redirects)
   - `DoorRoute::Tempo` → `cloak-sender` sidecar discovery & Windows loopback transport seam
4. **`cloak-cli`** — Adds `cloak rag index/search` and `cloak vault export/inspect`.

### Phase-2 Tauri v2 IPC Commands (`camelCase` JSON)
19. `discover_local_servers() -> DiscoveredLocalServerDto[]` (`kind`, `baseUrl`, `models: string[]`, `active: boolean`)
20. `set_local_server(baseUrl: string | null, model?: string) -> AppStateSnapshot` (rejects non-loopback URLs fail-closed)
21. `list_rag_folders() -> RagFolderDto[]` (`id`, `path`, `name`, `fileCount`, `chunkCount`, `tagCount`, `wikilinkCount`, `lastIndexedAt`, `watching`)
22. `add_rag_folder(path: string) -> RagFolderDto` (validates directory, indexes locally with SQLite FTS5, starts live watcher)
23. `remove_rag_folder(folderId: string) -> boolean`
24. `reindex_rag_folder(folderId: string) -> RagFolderDto`
25. `search_rag(query: string, limit?: number) -> RagHitDto[]` (`folderId`, `relativePath`, `citation`, `snippet`, `score`, `title`, `tags`, `wikilinks`)
26. `get_provider_credentials_status() -> ProviderCredentialsStatusDto` (`hasNearKey`, `hasVeniceKey`, `nearSidecarAvailable`, `nearSidecarPath`, `senderSidecarAvailable`, `torSocksAvailable`, `torSocksAddr`, `activeLocalServerUrl`)
27. `set_near_api_key(apiKey: string | null) -> ProviderCredentialsStatusDto` (saves encrypted via `SecretStore` or clears when `null`/empty)
28. `verify_near_tee(model?: string) -> NearAttestationResultDto` (`ok`, `model`, `modelServers`, `gpus`, `modelKeyFingerprint`, `gatewayTlsSha256`, `tlsProtocol`, `tlsKeyExchange`, `hybridPqc`, `summary`)
29. `set_venice_api_key(apiKey: string | null) -> ProviderCredentialsStatusDto`
30. `test_venice_connection() -> VeniceConnectionCheckDto` (`ok`, `modelCount`, `sampleModels: string[]`, `viaTor`, `latencyMs`, `summary`)
31. `list_vault_wallets() -> VaultWalletDto[]` (`id`, `kind`, `address`, `label`, `createdAt` — NEVER contains private key)
32. `create_local_wallet(kind: "tempo" | "venice" | "arc" | "zkapi", label: string) -> VaultWalletDto`
33. `export_cloakvault(passphrase: string, destinationPath: string) -> VaultExportResultDto` (`path`, `entryCount`, `sha256Prefix`, `summary`)
34. `inspect_cloakvault(sourcePath: string, passphrase: string) -> VaultInspectResultDto` (`version`, `exportedAt`, `entries: VaultWalletDto[]`)
35. `import_cloakvault(sourcePath: string, passphrase: string) -> VaultImportResultDto` (`importedCount`, `skippedDuplicates`, `wallets: VaultWalletDto[]`)

### ChatTurnRequest / ChatTurnResponse Fields
- `ChatTurnRequest`: requires `turnId: string`, a UUID made on screen for the turn. The response `id` and the `cloak://chat-outgoing` record carry it, so both land in the chat that asked.
- `ChatTurnRequest`: adds optional `useRag?: boolean` (defaults to `true` when RAG folders are attached).
- `ChatTurnRequest`: requires `history: ChatHistoryMessage[]` (`role: "user" | "assistant"`, `content: string`, `attachments: ChatAttachment[]`), the conversation's earlier answered messages, oldest first; Quick Bar and saved-page questions send `[]`. A message's `attachments` are the files sent with it whose text Chat still holds (command 67); an assistant message has none. The back end keeps the newest messages within 24,000 characters (`MAX_CHAT_HISTORY_CHARS`), counting their attached text and dropping whole messages from the oldest, and sends them between the notes and the new prompt. The secret scan covers them and their attached text with the prompt and notes, so a secret in an earlier message blocks a cloud turn before sending; Scrub & Send scrubs them too.
- `ChatTurnRequest`: requires `attachments: ChatAttachment[]` (`name`, `text`, `truncated`), the files sent with this message, `[]` for none. Attached files go only to Local AI, as on the Mac: a turn on any other route that carries attachments, in the request or in `history`, is refused with `Invalid input` "Attached files stay on this PC. Use them in a Local AI chat." right after the security profile check, before notes are searched or anything is sent. On Local AI each message's files go in front of its text in the Mac's block (`CloakChat/LocalContext.swift:1536`, `:1567`), with "this PC" for "this Mac". The secret scan reads the attached text too.
- `ChatTurnResponse`: requires `tokens: { input: number, output: number } | null`, what the provider counted for the reply: NEAR's from its completion's `usage`, Direct Venice's from the `usage` its stream ends with (`CloakChat/Venice.swift:530`). It is `null` when the provider reports none, and always for Local AI, Boundless and zkAPI, as on the Mac; Cloak never estimates it.
- `ChatTurnResponse`: requires `restoredCount: number`, the masked placeholders Cloak put back into a cloud reply on this PC; `0` for Local AI, blocked and failed turns.
- `ChatTurnResponse`: adds optional `citations?: RagCitationDto[]` (`relativePath`, `citation`, `snippet`) and `attestationSummary?: string | null` (populated on live NEAR TEE turns).
- `ChatTurnResponse`: requires `stopped: boolean`, set when `stop_chat_turn` ended the turn. It comes with a `failure`: Local AI's is `"mayHaveSent"` with an empty `reply`, as the Mac keeps none of a stopped local answer; a cloud turn's `reply` is "You stopped this message." and its `failure` says whether the request had gone out, with `sentRequest` set when it had.
- `ChatTurnResponse`: requires `failure: "notSent" | "mayHaveSent" | null`. `null` means an answer, or a blocked turn (`blocked: true`). `"notSent"` means Cloak stopped before contacting the provider: no key, no wallet, sidecar or VM not available, Tor not running, no local server answered, or the NEAR helper stopped before it sent the request. `"mayHaveSent"` means the request went out and the provider returned an error or an empty completion, or Cloak refused the NEAR reply. On a failure, `reply` says what went wrong; Chat shows it as a notice with a retry, never saves it, and never sends it back as history.
- `ChatTurnResponse`: requires `nearSignature: NearSignatureDto | null`, the NEAR response signature result. `state` is `"modelVerified"` or `"gatewayVerified"` (with `completion`, `algorithm`, `signerKey`, `requestHash`, `responseHash`), `"unavailable"` (with `completion: string | null`), `"invalidBlocked"` or `"unavailableBlocked"`. The two blocked states come with `failure: "mayHaveSent"`: the helper refused the reply and Chat shows a notice. `ActivityEntryDto.signatureStatus` keeps the result's title as text.
- `ChatTurnResponse`: requires `sentRequest: SentRequestDto | null`, the record `cloak://chat-outgoing` carried: `turnId`, `sentAt`, `route`, `model`, `destination`, `viaTor`, `message` (the new message exactly as the provider receives it, after secret scrubbing and masking), `maskedCount`, `maskedKinds`, `secretsScrubbed`, `secretKinds`, `earlierMessages`, `noteFiles`, `spendingMethod`, `spendingDetail`. It is `null` for local, blocked and `"notSent"` turns, and never holds a key, a header or unmasked text.

### Chat receipts (`camelCase` JSON)
57. `export_chat_receipt(request: SentRequestDto, signature: NearSignatureDto | null) -> string | null` (asks where to save, then writes an owner-only JSON receipt laid out like the Mac's, with only the fields Windows has: a SHA-256 of the outgoing message instead of its text, the spending and the signature result, with a SHA-256 over the canonical bundle. It leaves out the Mac's local-rewriting, restored-placeholder, attestation and code-signing fields, so the Mac app cannot load it; returns the first 10 characters of that digest, or `null` when cancelled)

### Model lists (`camelCase` JSON)
58. `list_provider_models(route: "near" | "venice" | "tempo" | "zkapi") -> unknown` (the provider's own model list, as JSON, exactly as it answered: NEAR's `/v1/models` through the NEAR helper, Venice's public `GET /models?type=text` without the key, Boundless's `/v1/models` through `cloak-sender` once a Tempo wallet exists (and Tor runs when token routing uses Tor), zkAPI's `/v1/models` once its VM is running. It refuses a route the security profile turns off and `"local"`. Chat reads the lists the way the Mac does: NEAR keeps its verified models when the live list fails, Venice offers private and TEE models that are online and not remapped, Boundless sorts by output price, zkAPI puts its recommended models first. Local AI lists the managed llama-server and the models `discover_local_servers` finds, found again each time the list opens)

### Pinned apps (`camelCase` JSON)
59. `set_app_pinned(appId: string, pinned: boolean) -> ()` (saves the app's `pinnedToMenuBar` in `connected-apps.json`, then rebuilds the tray menu and emits `cloak://state-changed`; an unknown app is `Not found`. `ConnectedAppDto` carries it as `pinned`. Connected apps saved before this read both new policy fields as off, as the Mac does. Each pinned app gets a row under "Private cloud through Cloak" at the top of the tray menu, worked out like the Mac's `PinnedAppCloud`: when the app's own route, or the default route, is not a cloud route the profile allows, the row is "{name} · Choose provider…" and lists the cloud providers the profile allows, and picking one sets the app's route and turns `localOnly` off; otherwise it is a tick "{name} · {detail}" that turns `localOnly` on or off, greyed out while Connected Apps or the app is paused ("Paused") or the profile allows no cloud ("Cloud blocked in Settings"), and reads the provider when ticked or "On this PC only" when not. While `localOnly` is on, the door sends the app's new requests to the local model and keeps its route, and `effectiveRoute` reads `"local"`. When a tray choice cannot be saved Cloak opens its window. The tray reads only the app's own route or the default, not its allowed alternatives, so the Mac's "{provider} fallback" never shows (row 85). The tray menu is rebuilt when what it shows changes, so an open menu is not replaced by an unrelated change, and "Improve a Skill" opens `https://regents.sh/techtree/services/skills` in the default browser, just above Quit)

### Read aloud (`camelCase` JSON)
60. `synthesize_speech(text: string) -> ArrayBuffer` (the text spoken by the voice that ships with Windows, through `Windows.Media.SpeechSynthesis`, at 1.5 times its default speed as on the Mac, returned as WAV bytes in a raw binary response rather than JSON; blank text is `Invalid input`, and on other systems it fails with "Read-aloud needs Windows." Chat cleans a reply first the way the Mac's `VoiceText.spoken` does, drops a voice that arrives after Stop or after another reply was chosen, and plays it through Web Audio)
61. `set_local_voice_auto_speak(enabled: boolean) -> AppStateSnapshot` (saves `localVoiceAutoSpeak` in `config.json`, off by default, then emits `cloak://state-changed`. While it is on, a new reply is read aloud when it arrives in the chat that is open on the Chat screen, as the Mac's `localVoiceAutoSpeak` does; restored history and replies in other chats are never read on their own)

### Connected app rules and Chat model picks (`camelCase` JSON)
62. `set_app_rules(appId: string, rules: AppRulesDto) -> ()` (saves one app's rules from its rules dialog in `connected-apps.json`, keeps its tray pin, rebuilds the tray menu and emits `cloak://state-changed`; an unknown app is `Not found`. `AppRulesDto`: `localOnly: boolean | null` (`null` leaves it as it is, so a tray change made while the dialog is open stands, as the Mac's `AppPolicySheet` does), `route: DoorRoute | null` (`null` follows the default route), `modelOverride: string` (trimmed; blank clears it), `allowedAlternatives: DoorRoute[]` (the app's own route and repeats are dropped, as `Door.updateAppPolicy` does), `dailyLimitMicroUsd`, `monthlyLimitMicroUsd`, `perRequestLimitMicroUsd: number | null` (`null` follows the global limits), `paused: boolean`. `ConnectedAppDto` carries the same rules as `localOnly`, `modelOverride`, `allowedAlternatives`, `paused` and the three limits, where `dailyLimitMicroUsd` is now the app's own limit, plus `reservedTodayMicroUsd`, `spentThisMonthMicroUsd` and `reservedThisMonthMicroUsd`. The door uses them as `CloakDoor/Door.swift` does: the routes it may use are the local model while `localOnly` is on, otherwise the app's route (or the default) followed by its allowed alternatives (`candidateRoutes`, 1409–1429); a request, a model list or a token count is refused with 403 `security_profile_blocked` only when the profile refuses every one of them (`route`, 1482–1486); it takes the first allowed route whose model list loads, reading an outside provider's list at most once a minute and the local list every time, and when none loads it returns the first failure, such as 503 `near_unavailable` (`resolveRouteAndModels`, 1432–1473). The model sent is the app's model override, then the model the request asked for, each only while the provider lists it, then the provider's pick (Local Models' model, or Chat's last pick for that provider, or Boundless's default) and then the first model listed; Boundless and zkAPI answer an OpenAI-shaped request for a model they do not list with 404 `model_not_found` (`prepare`, 1665–1717). Activity shows "asked → sent" when Cloak changed the model. The app's limits are checked before anything is sent, also while the global limits are off, and a request over one gets 402 `budget_limit_exceeded`. Switching on `localOnly` after a request came in stops it before it is sent with 403 `private_cloud_off`)
63. `set_app_paused(appId: string, paused: boolean) -> ()` (saves the app's `isPaused`, rebuilds the tray menu and emits `cloak://state-changed`; an unknown app is `Not found`. A paused app's new requests get 503 `app_paused` with "Connected app ‘{name}’ is paused in Cloak. Resume it in Connected Apps to allow new requests."; a request that came in before the pause is stopped just before it is sent with 503 `app_paused` and "This app is paused in Cloak. Resume it in Connected Apps to send new requests.", and its spending hold is released without a charge (`Door.swift` 1301–1327, 1395–1399). Other apps and Chat are not affected)
64. `set_chat_model(route: "near" | "venice" | "tempo" | "zkapi", model: string) -> AppStateSnapshot` (saves the model picked in Chat for that provider in `config.json` as `chatModels`, then emits `cloak://state-changed`; `"local"` or a blank model is `Invalid input`. A new chat on that provider starts on the saved model, also after a restart, and recipe drafting uses the saved NEAR model. When a provider no longer lists the saved model: NEAR and Boundless keep it and show it in the list, as the Mac's `nearModels` and `Wallet.model` do; Venice moves to its first online private model and saves that when its list loads (`VeniceMode.swift` 329–338); zkAPI uses its recommended model for the turn and keeps the saved one. Local AI keeps using `set_local_server`)

### Stopping a Chat turn (`camelCase` JSON)
65. `stop_chat_turn(turnId: string) -> ()` (stops the Chat turn `send_chat_turn` is answering under that id; a turn that has ended, or an unknown id, is left alone. A stop before the request opens means nothing is sent. Once it is open: Local AI's and Venice's request is dropped, which closes the connection; the NEAR helper is ended; zkAPI hangs up on `cloak-pay` in the VM, which cancels the request unspent while it waits for its turn, is held, or has not yet asked for its key, and otherwise lets it finish and be paid, so Chat says it may have reached zkAPI. A Boundless Tempo turn is not stopped: `cloak-sender` saves the payment channel's state during the exchange and has no way to cancel one part way, and the Mac has no stop for it either. Chat holds no spending reservation for its own turns, so a stop has none to settle or release)

### Welcome tour (`camelCase` JSON)
66. `mark_welcomed() -> AppStateSnapshot` (saves `welcomed: true` in `config.json`, then emits `cloak://state-changed`. The window calls it when it opens the welcome tour by itself, which it does once: with the first screen of the first launch, while `welcomed` is still false.)

### Attached files (`camelCase` JSON)
67. `read_chat_attachment(path: string) -> ChatAttachment` (`name`, `text`, `truncated`: the text of a file picked with Attach or dropped on Chat's message box, read on this PC the way the Mac's `LocalContext.fromPlainText` reads one (`CloakChat/LocalContext.swift:440`): links are followed first; a folder is `"{name}" isn't a text file.`; over 25 MB is `Couldn't read "{name}" (over 25 MB).`; UTF-16 with a byte-order mark is read as such, a NUL in the first 4 KB is `"{name}" isn't a text file.`, and other text is read as UTF-8, or else Latin-1; blank text is `"{name}" has no text.`; at most the first 12,000 characters are kept, with `truncated: true`. A PDF, photo, rich document, or audio or video recording is `Cloak can't read "{name}" on this PC yet. Attach a text or code file.` (rows 110 and 111). Each failure is `Invalid input`. Chat holds the text in memory only, as the Mac does (`Chat.swift:273`): a saved message keeps each file's `attachments` entry as `id`, `name` and `truncated`, never its text, and the text goes when the chat is deleted, saving is turned off, or Cloak closes. A saved reply also keeps `tokens` and `restoredCount`)

### Quick Bar to Chat (`camelCase` JSON)
68. `open_chat_with_draft(text: string) -> ()` (the Quick Bar's Open in Chat: shows the main window and emits `cloak://chat-compose` to it with `text`. The window opens a new chat and puts the text in its message box, after anything already there and a blank line, unsent, as the Mac's `Chat.compose` does (`Chat.swift:1258`))

---

## 5. Phase-2 Completion & Phase-3 Contract (`v0.6.4` Parity, Live Bridge, GGUF Runtime, Tor & Windows HCS / Hyper-V `zkAPI`)

### New Shared Rust Modules (`core/`)
1. **`cloak-core::bridge`** — 1:1 Rust port of `v0.6.4` `BridgeAsset` (`arcUSDC`, `baseUSDC`, `tempoUSDCe`, `ethereumETH`), `CrossRailBridgePolicy` fail-closed guardrails (`\$25` hard fee cap, `15%` standard / `40%` micro fee ratio, `SecurityProfile::PrivateCloud`, `SpendPolicy.allowed_networks`, EIP-3009 permit integrity), `BridgeTransferJournal` (owner-only JSON persistence), and `ChainBalanceSummary` (`Total: $X.XX` + per-chain `Arc`, `Base`, `Tempo`, `Ethereum` rows).
2. **`cloak-core::models`** — Manifest parser for Cloak's shared `reference/models.json` (`Inkling 2 Mini 2.6/2.4 bpw`, `Inkling 2 Mini Cyber IQ4_NL & Q6_K + mmproj-F16`, `Qwen 3.5 4B`, `Qwen 3.8 27B`), local disk installation scanner, hardware GPU/RAM detector (`CUDA` / `Vulkan` / `AVX2 CPU`), and streaming SHA-256-verified Hugging Face downloader (atomic `.part` → fail-closed SHA-256 check → rename).
3. **`cloak-core::tor`** — Managed Tor Expert Bundle (`tor.exe` / `tor`) lifecycle supervisor mirroring `CloakHost/Tor.swift` (`--defaults-torrc <absent>`, loopback SOCKS5 + `IsolateSOCKSAuth`, `--__OwningControllerProcess`, live `[notice] Bootstrapped N%` parser, 90s timeout, Windows Job Object `KILL_ON_JOB_CLOSE`) plus `CoverTrafficPolicy` (always-locked-ON invariant for `zkAPI` using `reference/cover.json`).
4. **`cloak-core::hyperv_guest`** — Windows HCS / Hyper-V (`AF_HYPERV`) sealed NIC-less Linux MicroVM supervisor:
   - Exact `vsock` port table matching `CloakHost` (`8012` relay, `8020` sender, `8021` pay, `8030` runner, `8742` door, `9050` tor) and Hyper-V `HV_GUID_VSOCK_TEMPLATE` (`00000000-facb-11e6-bd58-64006a7986d3`) port-to-GUID mapping.
   - HCS v2 ComputeSystem JSON generator (`SchemaVersion 2.1`, `LinuxKernelDirect` `Image` + `initrd.gz`, SCSI sealed LUKS2 `payment-disk.vhdx`, `HvSocket` allowlisted `ServiceTable`, **zero `NetworkAdapters`**).
   - Real Windows preflight checker (`check_hyperv_preflight()`) reporting OS version, Virtual Machine Platform / `vmcompute` readiness, `computecore.dll` probe, `x86_64` guest artifacts, LUKS2 payment disk, Tor binary, and copyable PowerShell remediation.
   - Dynamic `computecore.dll` HCS launcher + `AF_HYPERV` (`34`) socket connector + `TorRelay` (rejects non-SOCKS5 greeting `!= 0x05`) under `#[cfg(windows)]`.
5. **`cloak-door::sender`** — Framed wire client (`Y`/`R`/`S`/`K`/`L`/`P`/`A`) for `cloak-sender` (`--tcp 127.0.0.1:0` on Windows, `--unix` on Unix), powering live `DoorRoute::Tempo` (Boundless MPP), live per-chain RPC balance queries, and live Relay.link `"Bridge to other chains"` quotes/execution/status.
6. **`cloak-door::llama_runtime`** — Managed loopback `llama-server` / `cloak-rewriter-llama` process supervisor (Windows Job Object `KILL_ON_JOB_CLOSE`, `--host 127.0.0.1`, `--mmproj` vision pairing, `/health` probe).
7. **`cloak-door::zkapi`** — Framed `cloak-pay` wire client (`vsock 8021`: `R`/`C`/`V` requests, `H` holds, `A` answer, 16 MiB frame cap) wired into `CompositeUpstreamAdapter` for `DoorRoute::ZkApi`.
8. **`cloak-cli`** — Adds `cloak models list`, `cloak bridge quote`, `cloak tor status`, and `cloak hyperv check`.

### Phase-2/3 Tauri v2 IPC Commands (`camelCase` JSON)
36. `get_wallet_balances() -> ChainBalanceSummaryDto` (`totalFormattedUsd`, `totalEthText`, `isEthOnly`, `isLowBalance`, `exceedsBetaGuidance`, `chains: ChainBalanceRowDto[]`)
37. `quote_chain_bridge(request: BridgeQuoteRequestDto) -> BridgeQuoteDto` (`origin`, `destination`, `amountText`, `customRecipient?` → `requestId`, `origin`, `destination`, `amountInFormatted`, `amountInSymbol`, `amountOutFormatted`, `amountOutSymbol`, `feeUsd`, `etaSeconds`, `gaslessPermit`, `depositAddress`, `privacyNotice`, `circleNote`)
38. `execute_chain_bridge(request: BridgeExecuteRequestDto) -> BridgeTransferRecordDto`
39. `list_bridge_transfers() -> BridgeTransferRecordDto[]`
40. `refresh_bridge_transfer_status(requestId: string) -> BridgeTransferRecordDto`
41. `list_gguf_catalog() -> GgufCatalogSnapshotDto` (`gpuBackend`, `modelsDir`, `llamaServerAvailable`, `llamaServerPath`, `models: GgufModelStatusDto[]`)
42. `download_gguf_model(modelId: string) -> GgufModelStatusDto` (emits `cloak://model-download-progress` events)
43. `delete_gguf_model(modelId: string) -> boolean`
44. `get_managed_llama_status() -> ManagedLlamaStatusDto` (`running`, `modelId`, `modelName`, `baseUrl`, `gpuBackend`, `hasVisionMmproj`, `summary`)
45. `start_managed_llama(modelId: string) -> ManagedLlamaStatusDto`
46. `stop_managed_llama() -> ManagedLlamaStatusDto`
47. `get_phase3_runtime_status() -> Phase3RuntimeStatusDto` (`torState`, `torBootstrapPercent`, `torSummary`, `torSocksAddr`, `torBinaryPath`, `coverTrafficLockedOn`, `coverTargetCount`, `hypervPreflight: HyperVPreflightDto`, `vmState`, `vmSummary`, `zkapiReady`)
48. `start_tor_daemon() -> Phase3RuntimeStatusDto`
49. `stop_tor_daemon() -> Phase3RuntimeStatusDto`
50. `start_zkapi_vm() -> Phase3RuntimeStatusDto`
51. `stop_zkapi_vm() -> Phase3RuntimeStatusDto`

### Saved chats (`camelCase` JSON)
52. `read_chats() -> SavedChatsDto` (`saving: boolean`, `chats: SavedChatDto[]` newest first; each has `id`, `created` in milliseconds, `messages` oldest first, and `unreadable: boolean`, which is `true` with no messages when Windows can't open any of the chat's messages for this account)
53. `create_chat(id: string, created: number) -> boolean` (writes the chat only while saving is on and says whether it did; Chat calls it with the chat's first saved message)
54. `delete_chat(id: string) -> void` (removes the chat and its messages)
55. `set_chat_saving(saving: boolean) -> void` (on: chats and turns from then on are written; off: every saved chat is deleted)
56. `save_chat_message(chat: string, message: ChatMessage) -> void` (seals the message with DPAPI, bound to its chat and message id; a message for a chat that is not on disk writes nothing)

Chats live in `chat-history.sqlite3` in the app data folder: `chat_saving` holds one row while saving is on, and `chat_messages` rows go with their `chats` row. Foreign keys and secure delete are on. The first open at schema version 1 (`PRAGMA user_version`) drops the single-chat tables, which never shipped. Chat titles are the first 16 words of the first message, worked out on screen.

### Verify the installed Windows app

On a Windows machine with Hyper-V enabled, install the x64 setup executable or MSI. Windows requires administrator or Hyper-V Administrators access to manage VMs. [Microsoft’s Hyper-V access requirements](https://learn.microsoft.com/en-us/virtualization/api/hcs/reference/hcshresult)

Open Cloak, select **Private Cloud**, and click **Start Sealed VM**. The app reports the guest’s reply from port 8020 when Linux is ready. Click **Stop VM** to shut it down. The guest ships under `guest` in the application’s install directory.

To build the installers, fetch the pinned sources on a Linux Docker builder with `uv run scripts/fetch_sources.py` and run `guest/build.sh amd64`. Supply the resulting `Image` and `initrd.gz` to the Windows **builder** in `guest/build/amd64`. From `windows`, run `pnpm install --frozen-lockfile` followed by `pnpm tauri build --bundles nsis,msi -- --locked`. The existing release configuration also includes separately staged sidecars.

The **Windows Hyper-V guest boot** workflow tests both installers on separate, clean Windows Server 2022 and 2025 machines. The test opens the installed app, clicks its controls, and records the guest’s reply and shutdown in screenshots and JSON. It compares the installed files to independent checksums from the Linux build. To repeat the test on the exact same installers, run the workflow with their original GitHub Actions run ID while the guest and installer artifacts are available.

For host-side debugging, the standalone `verify_hyperv_boot` Cargo example in `windows/src-tauri` accepts a guest directory and a new receipt path. It exercises the desktop boot operation with temporary app data.

### Windows beta updates

In **General → Windows updates**, select **Check for updates**, then **Install and restart**. The Windows app checks its own beta feed only on request. Tauri verifies the downloaded installer and the version bound to its signature before handing it to Windows.

For a release, Authenticode-sign and timestamp the final setup file first. On the release Mac, run `uv run windows/scripts/sign-update.py --tag <windows-release-tag> --output <staged-feed.json> <final-setup.exe>` on those exact bytes. The optional MSI can be passed alongside the setup. This writes detached signatures and the feed, including installer hashes. The Windows update signing identity is stored in the release Mac's login Keychain, service `sh.regents.cloak.windows.updates`, account `release`. Back up that identity through the release owner's secure backup process. Its public key is in the Tauri configuration.

Upload the signed installer to the Windows draft release, verify that exact download on a clean Windows account, then publish the prerelease and its staged feed at `windows/beta-update.json` on main. The separate updater QA kit uses a disposable signing identity and a loopback feed. Only release installers go on the download page.

## Parity with Mac 0.6.11

| # | Gap | Status |
| --- | --- | --- |
| 1 | Chat remembers earlier messages; provider locks on the first message | Done in this change |
| 2 | Replies rendered as Markdown with a copy control on code blocks; failed requests shown as failures with retry | Done in this change |
| 3 | Several saved chats and a New Chat that opens the model picker (Mac 0.6.9) | Done in this change: chat list beside the transcript, New Chat or Ctrl+N moves to the model list, each chat can be deleted |
| 4 | Change model from the chat toolbar within one provider; a different cloud model opens a fresh chat (Mac 0.6.10) | Done in this change: another provider or cloud model opens a new chat; Local AI changes model in place |
| 5 | Inspect what was sent while waiting for a cloud reply, with a running timer on the send (Mac 0.6.11) | Done in this change: Preparing, then Sending with a timer and an eye that opens what Cloak sent; the eye stays on the reply, which can export a receipt |
| 6 | NEAR reply signature result shown on the message with details (Mac 0.6.9) | Done in this change: a blue or red line and edge on each NEAR reply opens the result, the full response and its signed hashes |
| 7 | Tray: pinned per-app cloud switch (Mac 0.6.5) and Improve a Skill (Mac 0.6.6) | Done in this change: Pin or Pinned on each app in Connected Apps; pinned apps lead the tray menu with a private cloud tick, or a provider choice when the app has no allowed cloud route; Improve a Skill opens the Skills service above Quit. Turning cloud off applies to new requests (the Mac also keeps requests still being prepared off the cloud) |
| 8 | Read replies aloud with the optional offline voice (Mac 0.6.11) | Done in this change for the voice that ships with Windows: Read aloud on each reply, which turns into Stop reading while it plays and stops when another reply is read, another chat opens, the Chat screen closes or the window is hidden; Read replies aloud automatically under Local Voice in General, off by default. Still open: the optional offline voice download. On Windows a new reply is read on its own only while the Chat screen is showing (the Mac also reads it while Settings is open in its separate window). Not built: stopping when the PC sleeps, and a voice chosen by the reply's language (Windows uses its default voice) |
| 9 | Model lists come from the provider instead of fixed lists in `windows/src/views/ChatView.tsx` | Done in this change: NEAR, Venice, Boundless and zkAPI list their models through `list_provider_models`; Local AI lists the running llama-server and the models found on this PC; the Mac's empty and failure lines and default picks; Quick Bar uses the NEAR model picked in Chat, or NEAR's default. The chosen model's price and size show on the line under the picker. Private Cloud's attestation picker uses the same verified NEAR list. A turn is sent with exactly the model the screen names; the app no longer swaps in a built-in model name. Each provider's pick is saved, and a new chat starts on it after a restart too (row 13, closed) |
| 10 | Math in replies (LaTeX) | Done in this change |

### Open gaps against Mac 0.6.11

Every row was checked against the Windows code on 5 December 2026: nothing on Windows does it, or only the part named. Mac file names are under `app/Sources/RegentsCloak/`. Rows marked **money** send or move funds; they can be built and exercised against stand-ins, but count as proven only after a real run on Windows that Sean has approved. Not gaps, because they are Apple features: the Services menu, Shortcuts and App Intents, AppleScript, Calendar/Reminders/Contacts, Apple Pay, Move to Applications. Darkbloom earning stays hidden on Windows on purpose.

| # | Area | Gap (Mac source) | Windows today |
| --- | --- | --- | --- |
| 15 | Chat | Attach an image and get offered a vision model (`ChatView.swift:2380`) | Vision tag and download in Local Models only |
| 16 | Chat | Dictate into the message box (`ChatView.swift:2517`) | Voice Inbox records and transcribes; no microphone in Chat |
| 18 | Chat | Response effort menu (`ChatView.swift:2818`) | None |
| 19 | Chat | Rewrite a turn and compare original with rewritten (`ChatView.swift:1367`, `:1481`) | Rewrite wording setting only |
| 20 | Chat | Review the cloud request before it goes (`CloudRequestInspectorSheet.swift:212`) | What Cloak sent opens once sending has started |
| 22 | Chat | Regex-only warning and Send Regex-Only (`ChatView.swift:1268`, `:1326`) | None |
| 23 | Chat | Tor and cover traffic switches under the message box (`ChatView.swift:2621`) | Fixed line of text in Chat; Tor switch in Apps & Firewall |
| 24 | Chat | Model tags in the picker: Ready, Downloading, Download needed, Vision, Tools (`ChatView.swift:3583`) | Price or size line under the picker |
| 25 | Chat | Projects menu and saved project profiles (`ChatView.swift:286`, `SettingsView.swift:1483`) | None |
| 26 | Chat | Export a NEAR chat as a trace; share, export and remove traces (`NearTraces.swift:91`, `NearGatewayView.swift:226`) | One signed receipt per request |
| 27 | Chat | Note on a cloud chat opened from a local one (`ChatView.swift:1006`) | None |
| 28 | Chat | Steps list for a local agent run (`ChatView.swift:1554`) | None |
| 29 | Quick Bar | Dictation (`QuickPrompt.swift:656`) | None |
| 30 | Quick Bar | Attach the clipboard or selection; search approved folders (`QuickPrompt.swift:95`, `:96`) | None |
| 31 | Quick Bar | Explain and Fix & Polish (`QuickPrompt.swift:740`) | None |
| 33 | Quick Bar | Choose the shortcut, with presets (`SettingsView.swift:975`) | Fixed Alt+Space |
| 34 | Safety | Popup when a secret is on the clipboard (`ClipboardSecretGuard.swift:216`) | None |
| 35 | Voice | Voice notes: open in chat, search, delete, import other audio and video (`VoiceNotesView.swift:67`) | Record, import WAV, highlights and suggested tasks |
| 36 | Voice | Optional offline voice download for read aloud (`LocalVoice.swift:542`) | Windows' own voice only |
| 39 | Connected Apps | Setup guide picker and name chips when connecting an app (`AgentsView.swift:2153`) | Name field and detected tools |
| 40 | Connected Apps | Clear Receipts and Manage Funds (`AgentsView.swift:821`, `:850`) | Receipts list |
| 41 | Connected Apps | Recover a quarantined ledger: Reveal Backup, Reset Ledger & Resume (`AgentsView.swift:566`) | Notice only |
| 42 | Connected Apps | Download, retry or remove the on-device personal-details model (`AgentsView.swift:641`) | Fail-closed switch only |
| 43 | Connected Apps | Change the port (`SettingsView.swift:3516`) | Shown, not editable |
| 45 | Local Models | Pause, continue or cancel a download (`DownloadSection.swift:51`) | Progress and Delete |
| 46 | Local Models | Unload after idle to free memory (`SettingsView.swift:3629`) | Stop button |
| 47 | Local Models | Thinking Depth (`SettingsView.swift:2957`) | None |
| 48 | Local Models | Unfiltered models switch (`SettingsView.swift:3107`) | Red label only |
| 49 | Local Models | Memory fit labels (`SettingsView.swift:2690`) | Working memory in GB; each model links to its Hugging Face page (opened only in the browser stand-in so far) |
| 50 | Local Models | Use Built-in clears an outside server (`SettingsView.swift:2914`) | Switches to one fixed model |
| 51 | Settings | Check for updates automatically (`SettingsView.swift:1019`) | Check button; a Changelog link opens the releases page (pressed only in the browser stand-in so far) |
| 52 | Settings | Restore Defaults (`SettingsView.swift:3698`) | Firewall preset reset only |
| 53 | Settings | How long a NEAR hardware check stays fresh (`SettingsView.swift:3636`) | Check on request |
| 54 | Settings | Show all Venice tiers (`SettingsView.swift:3640`) | Anonymous tier always hidden |
| 55 | Settings | Cover traffic log with clear and copy (`SettingsView.swift:3564`) | Switch only |
| 56 | Settings | Commands list and log viewer (`SettingsView.swift:3657`) | Recent Activity receipts |
| 57 | Settings | Local memory editor; import and sync with `~/.hermes` (`SettingsView.swift:1087`, `:1095`) | None |
| 58 | Settings | Share machine details with Local Mode (`SettingsView.swift:1078`) | None |
| 59 | Settings | Folder index size and clear (`SettingsView.swift:1204`) | Reindex and Remove per folder |
| 60 | Settings | Diagnostic report and crash notice (`SettingsView.swift:1753`) | None |
| 62 | Settings | Offline dataset: PubMed Central (`SettingsView.swift:1829`) | None |
| 63 | Trust | Build hash, release key fingerprint, verify commands; export trust bundle (`TrustProofsView.swift:185`, `:387`) | NEAR model key fingerprint and hardware check |
| 66 | Tray | Connected Apps, Funds, Models & Settings, Start or Stop Tor, Take a Tour, Check for Updates, version (`Menu.swift:348`) | Open, Quick Bar, status, pause apps, pinned apps, Improve a Skill, Quit |
| 67 | Tray | Panel: loaded model and unload, try a cloud model, live traffic, ask with Open Draft in Chat, download progress with cancel (`MenuPanel.swift:488`) | No panel |
| 69 | Funds | Terms gate before funds show (`WalletTermsGateView.swift:84`) | Reminder text |
| 70 | Funds | Address as a QR code (`WalletView.swift:1517`) | Copy address |
| 71 | Funds | Reveal one wallet's private key (`WalletView.swift:1373`) | Encrypted backup of all wallets |
| 72 | Funds | zkAPI expiry alerts (`ExpiryGuard.swift:25`) | None |
| 73 | Funds | Venice credit balance (`WalletView.swift:916`) | Key check only |
| 74 | Funds | zkAPI deposit steps and deposit history; deposit and model tiers table (`VWallet.swift:105`, `:287`, `:957`) | Address, bridge quote and presets; bridge history |
| 76 | Funds | NEAR gateway chats with token counts and usage (`NearGatewayView.swift:358`) | None |
| 77 | Funds, **money** | Pay Venice from the Base wallet and top up Venice credit (`WalletView.swift:733`, `:836`) | Venice key only |
| 78 | Funds, **money** | zkAPI withdrawal and withdraw before expiry (`VWallet.swift:500`, `:421`) | None |
| 79 | Funds, **money** | Send ETH (`VWallet.swift:199`) | None |
| 80 | Funds, **money** | Boundless: close channel, withdraw, emergency withdraw (`WalletView.swift:1262`, `:1594`) | Pays chats only |
| 81 | Funds, **money** | Arc to Base through Circle with steps; Arc Gateway deposit and status (`ArcWalletSection.swift:312`, `:260`) | Arc to Base through Relay |
| 82 | Funds, **money** | Send Arc USDC (`ArcWalletSection.swift:430`) | None |
| 83 | Funds, **money** | Buy with card through Stripe Link (`OnRamp.swift:221`) | None |
| 84 | Connected Apps | Default model typed once for every connected app, under "Default model & auto-failover" (`AgentsView.swift:511`) | Model override per app in its rules only |
| 85 | Tray | A pinned app whose own route is not an allowed cloud route but whose allowed alternative is gets the switch with "{provider} fallback" (`Menu.swift:42`) | Choose provider… |
| 86 | Connected Apps | Smart Private Cloud failover moves a request to another allowed provider after a rate limit or server error (`CloakChat/SmartPrivateRouter.swift:268`) | The switch is saved; the door does not act on it |
| 87 | Connected Apps | A paid request's spending hold is sized from the request and its answer is capped to fit the limit (`CloakDoor/Door.swift:2189`) | A fixed $0.05 hold, so a per-request limit under $0.05 refuses every paid request |
| 88 | Connected Apps | A request without a model is refused with "model is required." (`CloakDoor/Asked.swift:78`) | An OpenAI-shaped request without a model is sent with Local Models' model filled in |
| 89 | Connected Apps | A request asking for `"stream": true` is sent to the provider with `"stream": false` (`CloakDoor/Asked.swift:166`) and answered as one server-sent chunk and `[DONE]`, with masked names restored (`CloakDoor/Asked.swift:282`); `stream` must be true or false (`:85`) | An OpenAI-shaped request goes to the provider with the app's `stream` as it is: Local AI and Venice answer in server-sent events, which Cloak returns in one piece labelled `application/json`, without restoring masked names; NEAR's helper refuses it, with nothing sent. On `/v1/messages` the Anthropic bridge also asks the provider to stream, then cannot read the answer, so a streaming Anthropic request to Local AI or Venice fails |
| 90 | Chat | A Venice reply naming a model other than the one asked is refused (`CloakChat/Venice.swift:646`) | Not checked |
| 100 | App | Full License Notices… opens the bundled notices with each licence's full text (`CreditsView.swift:275`, `:338`) | Credits lists each part's licence name only; the installer ships no notices file or licence texts |
| 101 | App | Credits name every part that ships | Credits leave out the Linux image inside the Sealed VM and everything built into it; the web tools helper's Python, websockets and PyInstaller (`THIRD_PARTY_NOTICES.md` names them without licences) and Firecrawl Local's own crates; the workspace agent's Deno, nanocode-ts and sql.js, which are downloaded during the build and not kept; the Visual C++ and LLVM OpenMP runtimes; and `cloak-rewriter-llama`, named in `windows/src-tauri/tauri.windows.release.conf.json`. Five crates show "Unknown" because their sources were not on the Mac that wrote the list (arbitrary, derive_arbitrary, jiff-static, jiff-tzdb, zerocopy-derive), and optional crates such as jni are listed though a Windows build may leave them out |
| 110 | Chat | Attach a PDF, a scanned page or photo and use its text, or a rich document: RTF, Word or OpenDocument (`CloakChat/LocalContext.swift:515`, `:620`, `:569`) | Text and code files only; these are refused with a note |
| 111 | Chat | Attach an audio or video recording and use its transcript (`CloakChat/LocalContext.swift:822`) | Refused with a note |
| 112 | App | Closing the main window keeps Cloak running, and the menu bar icon or opening the app again brings the window back | Closing the main window removes it while Cloak keeps running in the tray; the tray's Open and the Quick Bar's Open in Chat then find no window, and opening Cloak again starts a second copy. Not checked on Windows |

### Closed since 5 December 2026

- **11, Stop a reply while it is written.** Built: while a Chat reply is on its way, Send turns into **Stop**, and Ctrl+. stops too, as Command-period does on the Mac (`ChatView.swift:2540`). Stop ends the request itself, not just its display (command 65). The turn then shows **Stopped**. A stopped Local AI reply keeps none of its text and shows "Nothing left this PC." with **Ask Again**, as the Mac's does (`ChatView.swift:1717`). A stopped cloud reply reads "You stopped this message." (`CloakChat/Venice.swift:287`) and says whether the request had gone out. The question is saved and the stopped notice never is, and a stopped reply is never read aloud, as on the Mac. Differences: the Mac offers Stop only for its own local model and for Venice (`ChatView.swift:1374`); Windows also stops NEAR and zkAPI turns. A zkAPI turn stopped after its request asked for its key is still answered and paid in the VM; Chat says it may have reached zkAPI. Boundless turns cannot be stopped on either: Send reads "Sending…" until the answer comes (command 65). A stopped Venice turn offers **Send Again** on Windows; the Mac's shows the notice only. The Quick Bar's Stop is row 32.
- **12, Reply text appears as it arrives.** Built: Local AI and Direct Venice replies are written on screen as they come (command 17), above the running timer. Venice's masked names are restored as the pieces arrive and a name split across two pieces waits until it is whole, so a raw or half-restored placeholder never shows, as with the Mac's `StreamingUnscrubber` (`VeniceMode.swift:549`). The finished reply then takes the place of the text written so far, with its details, and is read aloud once, when it is complete. A reply that is only blank space is a failure, as on the Mac (`CloakChat/Venice.swift:637`). Differences: NEAR, zkAPI and Boundless replies still arrive whole. The NEAR helper refuses streamed requests (`guest/near/src/chat.rs:623`) and checks the reply's signature over the whole answer, the zkAPI VM's payment service answers each request once, and `cloak-sender` returns Boundless's answer when its payment exchange ends. The Mac streams NEAR and zkAPI replies neither. The Mac asks outside local servers for whole replies (`Chat.swift:2432`); Windows streams from every local server. Before this change a blank local reply counted as an answer on Windows.

- **13, Chat model per provider kept after restarting.** Built: picking a NEAR, Venice, Boundless or zkAPI model in Chat saves it (command 64), and a new chat starts on it after a restart. A saved model the provider no longer lists follows the Mac's rule for each provider (command 64). Difference: Venice's saved pick is matched by its id only; the Mac also checks its privacy tier.
- **14, Attach files in Chat.** Built: in a Local AI chat, **Attach** under the message box opens the Windows file picker for one or more files (`ChatView.swift:2858`), and files dropped on the message box are read the same way, with the box outlined while they are over it (`ChatView.swift:2579`); **Reading…** shows while they are read (command 67). Each file waiting to go shows as a chip with its name, "· excerpt" when only its first 12,000 characters are kept, and an × to remove it. A file with the same name as one already waiting replaces it, and the files that cannot be read are named in a notice above the box that can be closed, as the Mac does. A message can be sent with files and no words; it then asks "Summarize the attached local files." (`Chat.swift:1510`). The text goes to the local model in front of the message (command 17), and earlier messages bring their files again while Chat still holds their text (`Chat.swift:2392`). Each sent file shows as a chip under its message; while its text is held, the chip opens it with **Copy Text** (`ChatView.swift:1823`); after Cloak restarts it reads "· Reattach to use", as on the Mac (`ChatView.swift:1746`). Sending, or opening another chat or provider, drops the files waiting and any still being read, as on the Mac (`Chat.swift:685`). A cloud chat has no Attach, a drop on it shows the Mac's notice, naming this PC and Local AI (`ChatView.swift:2583`), and the back end refuses any cloud turn carrying files (command 17); the secret scan reads attached text as well. Saved chats keep each file's name and whether it was cut, never its text. Differences: text and code files only (rows 110 and 111); the image and vision model part is row 15. A saved file keeps no kind or detail such as a page count. The Mac's popover is a dialog here, and its copy button reads Copy Text where the Mac's reads Copy. The messages say "this PC" and drop the Mac's mentions of speech and of file types Windows cannot read yet. The 12,000-character cap counts Unicode characters where the Mac counts what shows as one character, so text with emoji or combining accents is cut slightly sooner. Checked by the window build and the app's tests on a Mac, and on Windows by reading real files and by the refusal of a cloud turn carrying one; the file picker and dropping files on WebView2 are not yet run on Windows.
- **17, Token counts on replies.** Built: a NEAR or Direct Venice reply whose provider counted its tokens shows a small # at the end of its title line; its tip and its spoken name read as the Mac's do, such as "1,204 tokens in, 356 out" (`ChatView.swift:2205`). The counts are the provider's own, from NEAR's completion and from the end of Venice's stream (command 17), and are saved with the reply. Differences: none in what is shown; Local AI, Boundless and zkAPI replies show no count on either, because the Mac reads counts only from NEAR and Venice. The mark is a # where the Mac draws a number in a circle. Not yet run against NEAR or Venice from Windows.
- **21, Names restored.** Built: a cloud reply in which Cloak put back at least one masked name shows "Names restored" beside the eye that opens What Cloak sent (`ChatView.swift:1250`), with the Mac's tip naming how many placeholders it restored "on this PC in this reply" (command 17). It is saved with the reply. Before this change the count showed only as a line in the reply's guarantee list, "N alias(es) restored locally", which is gone. Differences: the label drops the Mac's "on this Mac", which is untrue here, and the count is in the tip, as on the Mac. Not yet run against a cloud provider from Windows.
- **32, Quick Bar Stop, Open in Chat and Copy Answer.** Built: the Quick Bar's answer is written as it arrives (command 17), and **Ask** turns into **Stop** while it is on its way (`QuickPrompt.swift:696`); a stopped answer keeps what had arrived and shows **Stopped**, or "Nothing left this PC." when nothing had. **Copy Answer** under any answer text copies it and hides the Quick Bar (`QuickPrompt.swift:909`, `:460`). **Open in Chat** hides the Quick Bar and opens its text in a new chat's message box, unsent (command 68, `QuickPrompt.swift:776`). Hiding the Quick Bar stops its answer and clears it, as the Mac's does (`QuickPrompt.swift:219`); before this change Windows kept the last text and answer. Its NEAR answers use the NEAR model picked in Chat (command 64), or NEAR's default. Differences: Shift+Enter is a new line, so Open in Chat has no key, where the Mac uses Shift+Return. Open in Chat is a button beside Scrub Secrets and stays off while the box is empty; the Mac's does nothing then. Copy Answer is a plain button with no "Answered 100% locally" line beside it. Checked by the window build only; the Quick Bar window is not yet run on Windows.
- **75, Arc public-ledger warning.** Built: the Bridge window shows "Public ledger. Arc's private transfers are not live yet. Anyone can see this transfer and this wallet's balance." whenever Arc is the source or the destination, in place of the Mac's "Public Ledger — Arc Privacy Sector Not Yet Live" section (`ArcWalletSection.swift:99`); the Mac's line about keeping the Arc key apart from the other wallets is left out because it was not checked for Windows. Seen only in the browser stand-in on a Mac.
- **49 (part), Open on Hugging Face.** Built: each model card in Local Models links to the model's page on Hugging Face (`SettingsView.swift:2777`), and the window may open `https://huggingface.co/*`. The link was pressed only in the browser stand-in; the installed app opening it in the Windows browser is unproven. Memory fit labels stay open as row 49.
- **37, Rules for one app.** Built: **Rules…** on each app in Apps & Firewall opens a dialog laid out like the Mac's `AppPolicySheet` (`AgentsView.swift:1508`): Use only the local model, Run with, Model override, Allowed alternatives, today's and this month's spending, daily, monthly and per-request limits, and Pause this app. **Save Rules** stays off while a limit is not a dollar amount, and the app row shows where it runs, its model override and how many alternatives it has. The door honours each rule (command 62). Differences: no project picker (row 25); the dialog's notes use plainer words than the Mac's; the row says "+1 alternative" where the Mac says "+1 fallback route"; no smart failover (row 86) and a fixed spending hold (row 87); the Mac refuses a request without a model (`CloakDoor/Asked.swift:78`) while Windows still fills Local Models' model into an OpenAI-shaped one; `/v1/models` returns the provider's list in the provider's order.
- **38, Pause or resume one app.** Built: Pause and Resume on each app row (`AgentsView.swift:1481`) and Pause this app in its rules, an amber Paused label on the row, and the Mac's answers to the calling app (command 63). Difference: the Mac also cancels that app's requests waiting in its queue the moment the pause is saved (`CloakDoor/Door.swift:583`); Windows has no such queue and stops them at the send step instead.
- **44, Windows-only Default model list.** Removed, with `set_default_route`'s model argument (command 7) and the door's reading of a saved NEAR name from it. The Mac's typed Default model is row 84.
- **61, Support links.** Built: a Feedback card in General, below Windows updates, with the Mac's four ways to reach the team (`SettingsView.swift:1776`): Patchbay (Primary) with Copy Agent Prompt and Open Patchbay…, Email with Copy Email and Email…, X, and GitHub. Each opens the Mac's address in the default browser or mail app, and the Mac's note that posts on Patchbay, X and GitHub are public sits below them. `windows/src-tauri/capabilities/default.json` now lets the opener open exactly these addresses and the Credits and tour links; it had no addresses before, so it refused every outside link. That setting is built into the app, so links open only from the next Windows build. Differences: a card in General rather than its own pane, with no Crash & Bug Diagnostics (row 60); a copy is confirmed with a notice; the agent prompt names the Windows app; the note drops "Please" and "private". Checked by the window build only; not yet run on Windows.
- **64, Welcome tour.** Built: the Mac's two-step tour (`TourView.swift`) in a dialog that keeps the keyboard and closes on Escape. It opens by itself once, with the first screen of the first launch (`RegentsCloakApp.swift:1055`), and the app saves that it has been shown (command 66); after that it opens from **General → Welcome Tour** or Ctrl+/. Step one shows what was found on this PC, Offline Chat, Coding Agents and Allowed connections with Private Cloud; step two shows This PC, Privacy Shield, Quick Bar and the wallet note with its guide. Differences: it opens over the current screen where the Mac opens Chat on Local mode, or NEAR when the recommended model does not fit; it has no hardware line and no Darkbloom row; it cannot start the recommended model's download or show its progress, and opens Local Models instead; Funds… is Private Cloud…; Quick Prompt & Sealed Agent Box is Quick Bar, without its Docs link or Shortcut… button; Privacy Shield points to the eye in Chat because Windows has no review before sending (row 20); Private Cloud reads "Cloud models from …" because Windows' Venice needs an API key. A PC that already ran an earlier build sees the tour once after updating.
- **65, Credits and licences screen.** Built: Credits & Licenses in General's new About card opens Credits, in four groups: outside programs (llama.cpp, Tor, libevent, Firecrawl Local, Browser Use), the eight built-in models, the 119 packages the window is built from, and the 726 crates of the app and its NEAR and sender helpers, each with its version and licence; below them, links to regents.sh/cloak, @regents_sh and Feedback. `scripts/windows_credits.py` writes the list to `windows/src/lib/credits.ts` from the lock files, Cargo's registry, `windows/node_modules`, the model catalog and `THIRD_PARTY_NOTICES.md`, and downloads nothing. When dependencies change, run `uv run scripts/windows_credits.py` again after `pnpm install` in `windows/` and a Cargo build. Differences: the Mac's credits are written by hand with a summary and link per part, while Windows lists every part it finds; no Full License Notices… (row 100); some parts are not listed yet (row 101); the window is titled "Credits"; the Mac also opens it from its app menu (`RegentsCloakApp.swift:34`), and Windows has no app menu. Checked by the window build only; not yet run on Windows.
- **68, Keyboard shortcuts.** Built: the Mac's menu keys (`RegentsCloakApp.swift:36`–`69`) with Ctrl for Command. Ctrl+, opens General; Ctrl+N starts a new chat from any screen; Ctrl+1 to Ctrl+4 open a new Local AI, NEAR TEE, Direct Venice or zkAPI chat; Ctrl+S starts or stops the Sealed VM; Ctrl+/ opens the tour. They work while typing, as on the Mac, and do nothing while a dialog is open. Differences: Ctrl+3 opens Direct Venice, where the Mac opens the pay-per-prompt provider picked in its settings (Boundless unless Venice was chosen); a key the security profile does not allow shows a short reason, where the Mac greys out the menu item; Ctrl+4 asks for the Sealed VM to be started first when zkAPI is not ready, as Windows' Chat does; Ctrl+S stops the Sealed VM where the Mac pauses Cloak. The row also named keys for cover traffic and Funds, but the Mac has none (`RegentsCloakApp.swift:62`, `:66`); it has none for the Quick Bar or Credits either, and the Quick Bar keeps Alt+Space. Checked by the window build and by running the key handling outside the app; not yet run on Windows, so it is not shown yet that WebView2 leaves these keys to the app.

The Windows 11 job checks Chat in the installed app: `windows/scripts/verify-windows-workspace.cjs` runs `windows/scripts/verify-win11-history.cjs` while the starter model is serving. It covers saving off, two saved chats across restarts, Windows protection of each message, deleting one chat, a failed turn asked again, and a blocked private key. It does not prove that the model used earlier messages. It also checks read aloud: Windows' own voice must return audible speech as a WAV file, Read aloud must play a reply and finish, and with Read replies aloud automatically on a new reply must be played without a press. It checks that a Local AI reply appears piece by piece and that Stop ends it: the text on screen must grow while the reply is still arriving, and after Stop the turn must show as stopped with nothing kept. It checks a connected app through the real local gateway: a paused app is refused, the same app is answered once resumed, and its pause, its limits and a saved Chat model are still there after the app restarts. It does not prove that the local model itself stops working after Stop, only that Cloak stops waiting; no cloud provider is called, so streaming from Venice and Stop on NEAR, Venice and zkAPI are covered only by the tests that run without Windows. It checks the welcome tour and the menu keys: the tour must open by itself on the first launch of a new Windows account and on no later launch, Ctrl+, must open General, Ctrl+/ must open the tour, Escape must close it and Ctrl+1 must open Chat. The four installer jobs also require the tour on their first launch and skip it through Windows' own accessibility interface. Ctrl+2 to Ctrl+4, Ctrl+S, the outside links, copying, and the Credits screen are not exercised on Windows. It checks attached files through the app's own commands: a long text file is read as its first 12,000 characters and a UTF-16 one whole, a PDF and a binary file are refused, the local model answers a turn with a file attached, and a NEAR turn carrying a file, in the message or in an earlier one, is refused before anything is sent. The file picker, dropping files on the window, the file chips, token counts, Names restored, and the Quick Bar's Stop, Open in Chat and Copy Answer are not exercised on Windows.
