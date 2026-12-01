# Regents Cloak — Architecture & Tech Stack Reference

> **Release scope:** `v0.6.2` Beta (`0.6.2-351`) + `main` (`regents-ai/cloak`, MIT license).  
> **Last verified against source:** `2026-12-01`.  
> **Audit status:** Beta software. Cloak includes bounded formal checks (`formal/` Everystate TLA+ and OpenShell Z3 SMT proofs), but its full implementation has not yet undergone an independent third-party security audit.

Complete code-level map of Regents Cloak's architecture, modes, security boundaries, cryptography, wallets, local inference workers, guest microVM, and native macOS shell — showing both **where each component lives in the codebase** and **how it executes at runtime**.

For the external integration registry, competitive landscape, ranked integration opportunities, and product ideation, see [`INTEGRATIONS.md`](../INTEGRATIONS.md).

---

## Table of Contents

- [0. System Overview: Modules, Binaries, Ports, Keychain & Security Profiles](#0-system-overview-modules-binaries-ports-keychain--security-profiles)
- [1. Local AI: Triple-Engine Inference, Local Servers, RAG & Offline Voice](#1-local-ai-triple-engine-inference-local-servers-rag--offline-voice)
- [2. Private Cloud Inference: NEAR TEE, Venice, Boundless/Tempo, zkAPI & Smart Failover](#2-private-cloud-inference-near-tee-venice-boundlesstempo-zkapi--smart-failover)
- [3. Wallets, Cross-Rail Bridging (Relay.link + CCTP V2) & `.cloakvault` Recovery](#3-wallets-cross-rail-bridging-relaylink--cctp-v2--cloakvault-recovery)
- [4. CloakDoor (`127.0.0.1:8742`), Universal Privacy Shield & Spend Guardrails](#4-cloakdoor-1270018742-universal-privacy-shield--spend-guardrails)
- [5. Local Prompt Rewriter (`Qwen 3.5 9B`) & Detail Suggestions](#5-local-prompt-rewriter-qwen-35-9b--detail-suggestions)
- [6. Tor Network, NIC-less Linux MicroVM, Cover Traffic & Local Agent Box](#6-tor-network-nic-less-linux-microvm-cover-traffic--local-agent-box)
- [7. Inference Serving — Darkbloom Earn & Event-Driven Background QoS](#7-inference-serving--darkbloom-earn--event-driven-background-qos)
- [8. Cryptography, Post-Quantum Trust & Formal Verification (`formal/`)](#8-cryptography-post-quantum-trust--formal-verification-formal)
- [9. Native macOS Shell, Automation, CLI, Offline Data & Distribution](#9-native-macos-shell-automation-cli-offline-data--distribution)

---

## 0. System Overview: Modules, Binaries, Ports, Keychain & Security Profiles

### Host Swift Packages (`app/Package.swift`, `host/Package.swift`, Swift 6.2, macOS 26+)

| Target / Package | Path | Role |
| :--- | :--- | :--- |
| `RegentsCloak` | `app/Sources/RegentsCloak/` | Native SwiftUI + AppKit menu-bar & window app, Liquid Glass popover, Settings, Funds, Trust & Proofs drawer, Voice Notes, macOS Services, App Intents, and `DarkbloomQoSMonitor` |
| `CloakSupervisor` | `app/Sources/CloakSupervisor/` | Lifecycle state machine (`Phase`), SHA-256 manifest verification, `RuntimePackManager` (on-demand slim packs), `ModelDownload`, `DirectSender` (non-VM Venice/NEAR HTTPS), `LocalWeightCacheReuse`, `CoverTraffic`, `PaymentDisk`, and local worker dispatch |
| `CloakChat` | `app/Sources/CloakChat/` | ChaChaPoly-encrypted `ConversationStore`, `SecurityProfile`, `LocalModelCatalog`, `LocalServerDiscovery`, `LocalFolderRAGIndex` (SQLite FTS5 + `NLEmbedding`), `ProjectProfile`, `LocalContext`, `VoiceNotesStore`, `LocalToolDetector`, `AgentAutoWirer`, `SmartPrivateRouter`, `SpendGuard`, `CloudReceiptBundle`, `CrossRailBridge`, `ArcWallet`, `WalletRecoveryVault`, `ExpiryGuard`, and NEAR/Venice/Tempo/zkAPI/Agent clients |
| `CloakDarkbloom` | `app/Sources/CloakDarkbloom/` | Isolated Darkbloom Inference Serving state machine (`DarkbloomMode`), live signed-binary & loopback control adapter (`DarkbloomLive`, `DarkbloomContract`), local coding-agent coexistence (`DarkbloomHandoff`), and deterministic QoS / boundary scheduler (`ServingQoS`) |
| `CloakDoor` | `app/Sources/CloakDoor/` | Localhost-only (`127.0.0.1:8742`) dual-protocol **Anthropic Messages (`/v1/messages`) + OpenAI (`/v1/chat/completions`, `/v1/models`)** gateway (`Door`, `HTTP`, `Anthropic`, `Asked`), `PrivacyShield` (Secret Tripwire + reversible alias masking), `NeuralPIIDetector` (`NewmeanPII`), stdio **MCP Privacy Firewall** (`MCPPrivacyProxy`), and `ScrubEngine` |
| `CloakControl` | `app/Sources/CloakControl/` | Owner-only Unix-socket control protocol (`ControlSocket`, `StatusDocument`, `Reason`), `KeychainStore`, `PostQuantumReleaseSignature` (FIPS 204 `ML-DSA-65`), `DiagnosticReport`, and App Group `WidgetBridge` |
| `CloakWidgets` | `app/Sources/CloakWidgets/` | WidgetKit extension (Control Center switches + Desktop Privacy Posture widget) |
| `cloak` | `app/Sources/cloak/` | Native CLI (`status`, `start`, `pause`, `resume`, `stop`, `verify`, `doctor`, `verify-release`, `crypto-status`, `scrub`, `mcp-proxy`) via `swift-argument-parser 1.8.2` |
| `CloakHost` | `host/Sources/CloakHost/` | Apple `Virtualization.framework` NIC-less guest boot, bundled `tor` child process, `vsock` relays (`Relay`, `Sender`, `Pay`, `Runner`, `TorRelay`), and framed `WorkerChannel` IPC |
| `RewriterKit` | `rewriter-kit/Sources/RewriterKit/` | Shared binary framed IPC wire protocol (`Frames`), multi-turn `Conversation`, and `<think>` `Reply` splitter shared across all three local workers |

### Bundled & On-Demand Helper Binaries

Production builds (`app/build.sh` slim mode, default) ship a **~26 MB core `.dmg`** and fetch heavy runtimes on demand as SHA-256-pinned, Apple-notarized runtime packs (`RuntimePackManager.swift`):

| Binary / Runtime Pack | Built From | Delivery | Pinned Upstream | Role |
| :--- | :--- | :--- | :--- | :--- |
| `worker/cloak-rewriter-llama` | `llama-worker/` | Bundled in `.app` | `ggml-org/llama.cpp` `b12858` (`bf062c60`) + `libmtmd` | Sandboxed zero-HTTP Metal GGUF worker (prompt rewriter, GGUF chat, Ora vision `mmproj`, 44 MB Unfiltered LoRA) |
| `worker/cloak-worker-nano` + `worker/nano` | `nano-worker/` | Bundled in `.app` | `justrach/nanoattention` `v0.3.4` (Zig + Metal) | Sandboxed NVFP4 + Single-Sync DFlash 2 speculative decoding + native Metal vision + persistent KV cache worker |
| `worker/cloak-worker-vmlx` + `mlx-swift_Cmlx.bundle` | `vmlx-worker/` | On-demand pack (`Cloak-Runtime-vmlx-*.tar.gz`) | `osaurus-ai/vmlx-swift` (`52fdb628`, pure Swift, zero Python) | Sandboxed Apple Silicon MLX + JANGH2 + DSpark local chat & vision worker |
| `near/cloak-near` | `guest/near/` | Bundled in `.app` | `dcap-qvl =0.7.1`, `rustls 0.23` (`aws-lc-rs`, `X25519MLKEM768`), `chacha20poly1305 0.11` | Native arm64 Rust Intel TDX + NVIDIA GPU TEE verifier, E2EE v3, & Ed25519 signature verifier for NEAR AI Cloud |
| `sender/cloak-sender` | `guest/sender/` | Bundled in `.app` + Guest VM | `mpp =0.20.0`, `alloy 2.1.0`, `tempo-alloy =1.11.0`, `reqwest 0.13` (`rustls`) | Direct HTTPS Venice/Arc/CCTP/Relay helper on host & Tor-routed sender inside Linux guest |
| `tor/tor` + `tor/libevent-2.1.7.dylib` | `host/build.sh` | Bundled in `.app` | Tor Browser `16.0.1` (`tor 0.4.9.16`) | Host-managed Tor client bound to owner-only Unix SOCKS5 socket (`IsolateSOCKSAuth`) |
| `guest/Image` + `guest/initrd.gz` | `guest/build.sh` | On-demand pack (`Cloak-Runtime-linux-vm-*.tar.gz`) | Linux arm64 kernel + initramfs: `cloak-sender`, `cloak-pay`, `zkapi-walletd`, `zkapi-clientd`, `Node.js 24.22.2`, `Pi 1.3.0`, `NVlabs/SoL-Pi` (`097fad01`), `everystate 0.4.4` | Ephemeral NIC-less Linux microVM (`2 vCPU`, `1 GiB RAM`, `vsock`-only; no `VZVirtioNetworkDevice`) |

### Host ↔ Guest `vsock` Port Map

| `vsock` Port | Direction | Host Owner | Guest Service |
| :---: | :--- | :--- | :--- |
| `8012` | Guest → Host | `CloakHost/Relay.swift` | Guest daemon → Host `cloak-rewriter-llama` (startup check) |
| `8020` | Host → Guest | `CloakHost/Sender.swift` | `cloak-sender` (Tor-routed Venice, Boundless/Tempo, Arc/CCTP, Relay.link) |
| `8021` | Host → Guest | `CloakHost/Pay.swift` | `cloak-pay` (zkAPI Anon Inference payer + `zkapi-walletd` over Tor) |
| `8030` | Host → Guest | `CloakHost/Runner.swift` | Guest `cloak-runner` (sandboxed `Pi` coding agent box) |
| `8742` | Guest → Host | `CloakHost/Guest.swift` → `CloakDoor/Door.swift` | Guest agent → Host CloakDoor gateway (same gateway served on `127.0.0.1:8742` for Mac apps) |
| `9050` | Guest → Host | `CloakHost/TorRelay.swift` → `Tor.swift` | Guest outbound TCP/DNS → Host `tor` Unix SOCKS5 socket |

### macOS Keychain Items (`KeychainStore.swift`, This Device Only)

All seven secrets flow through `app/Sources/CloakControl/KeychainStore.swift` (`kSecAttrAccessibleWhenUnlockedThisDeviceOnly`, zero iCloud sync). Provisioned builds (`367G3Z7G3J.sh.regents.cloak`) use macOS's **Data Protection Keychain** (`kSecUseDataProtectionKeychain = true`) with non-destructive read fallback from legacy login-keychain items on upgrade.

| Service Identifier | Account | Owner File | Holds |
| :--- | :--- | :--- | :--- |
| `sh.regents.cloak.conversations` | `conversations` | `CloakChat/Keychain.swift` | 256-bit ChaChaPoly master key sealing saved chats, `agents` key hashes, and Tempo `wallet/deposit` |
| `sh.regents.cloak.paydisk` | `payment disk` | `CloakSupervisor/PaymentDisk.swift` | 256-bit key unlocking guest 1 GiB sparse LUKS2 disk (`payment-disk.img`) for zkAPI |
| `sh.regents.cloak.wallet` | `<0xAddress>` | `CloakChat/Remote.swift` (`WalletKeychain`) | 32-byte private key for Boundless / Tempo (`USDC.e`, Chain `4217`) |
| `sh.regents.cloak.venice-wallet` | `<0xAddress>` | `CloakChat/Remote.swift` (`VeniceWalletKeychain`) | 32-byte separate private key for Venice Base (`USDC`, Chain `8453`) |
| `sh.regents.cloak.arc-wallet` | `<0xAddress>` | `CloakChat/Remote.swift` (`ArcWalletKeychain`) | 32-byte separate private key for Circle Arc (`USDC`, Chain `5042`) |
| `sh.regents.cloak.near` | `near` | `CloakChat/Near.swift` (`NearKeychain`) | User's NEAR AI Cloud API key |
| `sh.regents.cloak.venice` | `venice` | `CloakChat/Keychain.swift` (`ProviderKeychain.venice`) | User's optional Venice Inference API key |

### Enforceable 3-Tier Security Profiles & Isolation Boundaries

Controlled in **Settings → General → Allowed connections** (`app/Sources/CloakChat/SecurityProfile.swift`), enforced instantaneously across UI, CloakDoor (`HTTP 403 security_profile_blocked`), Supervisor, CLI, AppleScript, and Widgets with no restart:

| Security Profile | Raw Value | Permitted | Hard-Blocked |
| :--- | :--- | :--- | :--- |
| **`Local Mac only`** | `localOnly` | Local AI chat, loopback `127.0.0.1` servers, Local Access, Folder RAG, Voice Notes, CloakDoor on `Local ($0)`, Darkbloom `Local Only`, explicit model/offline-data downloads | All cloud chat modes, cloud CloakDoor rails, wallets/RPCs, Tor/VM startup, app-attribution headers, Darkbloom `Network + Local` |
| **`zkAPI only`** | `anonCloud` | Everything in `Local Mac only` + Tor + NIC-less microVM + `zkAPI Anon Inference` (chat, CloakDoor, Pi Agent) | Account/reusable-wallet cloud rails (`NEAR`, `Venice`, `Boundless`), Arc/Relay bridges, app-attribution headers, Darkbloom `Network + Local` |
| **`Cloud allowed`** *(default)* | `privateCloud` | All 4 chat modes, Smart Private Cloud failover, all 5 CloakDoor rails, Arc/Base/Tempo/ETH wallets & Relay.link bridge, Darkbloom `Network + Local` | Per-thread mode locking and Local-Only boundary for Local Access / RAG / Voice Notes still strictly enforced |

**Strict Isolation Invariants:**
- **Per-thread context only:** Every request constructs messages strictly from the active `Conversation`'s own turns; no model can read across threads.
- **Mode locked on first turn:** First turn stamps `Conversation.kind` (`.llama`, `.near`, `.token`, `.v`) permanently.
- **Offline-only Local Access & RAG boundary:** Local Access (Mac snapshot, Hermes-compatible `USER.md`/`MEMORY.md`, Approved Folders, attachments, Calendar/Reminders/Contacts), SQLite FTS5 Folder RAG, and Local Voice Notes are wired **exclusively** inside `Chat.ask(_:in:)` for Local Mode. Cloud modes, Agent, and `CloakDoor` have zero code path to them.

---

## 1. Local AI: Triple-Engine Inference, Local Servers, RAG & Offline Voice

**Privacy model:** Once weights are downloaded (HTTPS from HuggingFace with strict SHA-256 verification), Local AI runs 100% offline on Apple Silicon with zero network calls, accounts, or token fees.

### 1.1 Triple Sandboxed Local Workers (Shared `RewriterKit.Frames` IPC)
All three workers run as separate App-Sandboxed helpers communicating over stdin/stdout binary frames (`L` load, `Q` query, `P` partial token stream, `A` final JSON answer with `reasoning_content`, `C` cancel):

1. **`vmlx-worker` (`cloak-worker-vmlx`):** Pure-Swift `osaurus-ai/vmlx-swift` (`52fdb628`) runtime with Apple MLX, JANGH2/JANG_2L/JANG_4M quantization, DSpark MTP speculative decoding, and MLX vision (`MLXVLM`) — zero Python dependency. Loaded on demand via `Cloak-Runtime-vmlx-*.tar.gz`.
2. **`nano-worker` (`cloak-worker-nano` + `nano`):** Sandboxed Swift bridge (`NanoWorkerCore`) to `justrach/nanoattention` (`v0.3.4`, Zig + Metal) for NVFP4 + Single-Sync DFlash 2 speculative decoding, native Metal vision, and persistent KV prefix caching (`inkling-safe.json`).
3. **`llama-worker` (`cloak-rewriter-llama`):** Sandboxed zero-HTTP Metal `llama.cpp b12858` (`bf062c60`) + `libmtmd` vision projector (`mmproj`, video/ffmpeg disabled, per-engine random media marker), supporting NVFP4, Q2_0/Ora, `inkling2_loop`, `--lora` (44 MB uncensored LoRA), `reasoning_effort`, GBNF grammar constraints, and `abort_callback` mid-chunk cancellation.

### 1.2 Hardware-Tiered Model Catalog & Weight Reuse
Defined in `reference/models.json`, `app/manifest.py`, and `app/Sources/CloakChat/LocalModelCatalog.swift`:
- **8 GB+ Macs:** `Qwen 3.5 4B` (`qwen35-4b-vmlx`, MLX 4-bit + Vision, 2.94 GB).
- **16 GB+ Macs:**
  - `Inkling 2 Mini (Fast · JANGH2)` (`vmlx`, 10.21 GB, ~5.6 GB working RAM — default recommended on 16 GB+ Macs).
  - `Inkling 2 Mini (Compact + Vision · Ora 2.6bpw)` (`llama` + `libmtmd`, 9.09 GB incl. 642 MB `mmproj`, 97.9% benchmark retention, Photos Q&A + optional 44 MB Unfiltered LoRA).
  - `Inkling 2 Mini (Ultra-Compact + Vision · Ora 2.4bpw)` (`llama` + `libmtmd`, 8.41 GB incl. 642 MB `mmproj`, 96.3% retention, Photos Q&A + LoRA).
- **24 GB–32 GB+ Macs:** `Inkling 2 Mini (24 GB GGUF)` (Unsloth UD-Q3, 13.63 GB), `Inkling 2 Mini (Full Quality GGUF)` (Xylolabs NVFP4, 17.63 GB), `Inkling 2 Mini (Full Quality + Vision · DFlash 2)` (`nanoattention`), `Qwen 3.8 27B` (`vmlx`), `Qwen 3.8 Flash Next JANG_2L` (`vmlx`).
- **192 GB+ Macs:** `Qwen 3.8 Flash Next JANG_4M` (`vmlx`) + catalog recommendations for 594B/17B-active models.
- **Zero-Duplicate Weight Reuse (`LocalWeightCacheReuse.swift`):** Automatically detects and reuses matching verified weights already present in local HuggingFace / LM Studio / Ollama caches via zero-copy APFS `clonefile(2)` where eligible.
- **Loopback Local Server Auto-Discovery (`LocalServerDiscovery.swift`):** Probes strictly `127.0.0.1` (`nonLoopbackRejected` fail-closed) to discover and use existing local servers with zero duplicate downloads: **Splash** (`:8000`), **TensorFold** (`:8080`), **mlx-serve** (`:11234`), **LM Studio** (`:1234`), **Ollama** (`:11434`), and **Darkbloom Local** (`~/.darkbloom/local.json`).

### 1.3 Local Access, Persistent Folder RAG, Project Profiles & Offline Voice Notes
- **Local Access (`LocalContext.swift`):** Opt-in local-only Mac snapshot, Hermes-compatible `USER.md`/`MEMORY.md` (`~/.hermes/memories/` bidirectional sync), Approved Local Folders, per-turn attachments (`PDFKit` + on-device Vision OCR fallback, image OCR / multimodal `mmproj` Photos Q&A, `.docx`/`.rtf`/`.odt`, plain/UTF-16 code), and macOS Calendar/Reminders/Contacts (`EventKit` / `Contacts`).
- **Local Folder RAG (`LocalFolderRAGIndex.swift`):** Persistent owner-only SQLite FTS5 (`BM25`) + Apple `NaturalLanguage` (`NLEmbedding`) hybrid index over approved folders with exact line/page citations (`L10-L42`), Obsidian YAML frontmatter (`title`/`tags`/`aliases`) & 1-hop `[[wikilink]]` expansion (`MarkdownNoteMetadata`), event-driven macOS `FSEvents` live reindexing (`LocalFolderRAGWatcher`), and hard exclusion of `.obsidian`, dotfiles, `.env*`, `.pem`, `.key`, `.cloakvault`, SSH keys, and secrets files (`isAllowedFile`).
- **Saved Project Profiles (`ProjectProfile.swift`):** Per-project presets binding isolated approved folders, custom Private/Project Terms for Privacy Shield, and CloakDoor model overrides.
- **100% Offline Voice Notes (`LocalVoice.swift`, `VoiceNotesStore.swift`, `VoiceNotesView.swift`):** Live mic dictation and local audio/video file transcription via Apple on-device `SpeechAnalyzer`, paired with local Apple Silicon summarization and action-item extraction stored inside owner-only (`0700`, `.metadata_never_index`) Application Support folders.

---

## 2. Private Cloud Inference: NEAR TEE, Venice, Boundless/Tempo, zkAPI & Smart Failover

| Rail | Privacy / Trust Model | Auth & Payment | Transport & Code Ownership |
| :--- | :--- | :--- | :--- |
| **NEAR AI Gateway** (`Chat.Kind.near`) | Hardware-attested **Intel TDX + NVIDIA GPU TEE** verified independently by Cloak (`dcap-qvl =0.7.1`, Intel Trust Authority PS384 JWT, pinned `reference/near-pins.json`) + **E2EE v3** (`X25519` + `HKDF-SHA256` + `XChaCha20-Poly1305` with per-field AAD) + Ed25519 `/v1/signature/{id}` response verification (`provider_tee` / `gateway`) + hybrid PQ TLS (`X25519MLKEM768`). No prompt rewriter by default. | User's NEAR AI Cloud API key (`sh.regents.cloak.near`). Optional local-only Letta Trajectory v1 trace export (`NearTraceExporter.swift`; never uploaded by Cloak). | Native Rust helper `cloak-near` (`guest/near/`), optional 2-circuit Tor (`NearMode.swift`, `Near.swift`) |
| **Venice AI** (`Chat.Kind.token`, toggle) | Provider-reported `Private` and `TEE` zero-data-retention models (strict tier-change retirement; Cloak does not verify a Venice TEE quote). Protected by Universal Privacy Shield + optional local prompt rewriter. | Dedicated **Base USDC** wallet (`sh.regents.cloak.venice-wallet`, SIWE + HTTP `x402` EIP-3009 top-ups + persistent `VeniceTopUpGuard`), optional card top-up, or BYO Venice API key (`sh.regents.cloak.venice`). | Optional **Direct HTTPS** (`DirectSender.swift`, no VM needed) or **Tor microVM** (`vsock:8020` → `cloak-sender`, per-conversation Tor circuit). `VeniceMode.swift`, `Venice.swift`, `VeniceWallet.swift` |
| **Boundless + Tempo** (`Chat.Kind.token`, default) | Accountless HTTP 402 Machine Payments Protocol (`MPP`) payment channels with local prompt rewriter + Privacy Shield over per-conversation Tor circuits. Serves Anthropic Claude and frontier open models. | Dedicated **Tempo Mainnet (`4217`) `USDC.e`** wallet (`sh.regents.cloak.wallet`), cooperative instant `Close`, unilateral on-chain `Withdraw` (15-min grace period). | `vsock:8020` → `cloak-sender` (`mpp =0.20.0`, `tempo-alloy =1.11.0`, `https://api.inference.boundless.network/mpp`, `https://rpc.tempo.xyz`). `Wallet.swift`, `Remote.swift` |
| **zkAPI Anon Inference** (`Chat.Kind.v`, "Paranoid Mode") | Maximum payment anonymity: **fresh one-time zero-knowledge spend credential (`zkapi-v2-note-bound-v1`) per turn** + local prompt rewriter + per-conversation Tor circuit. Serves Anthropic Claude and frontier models. | Reusable Ethereum Mainnet `ETH` deposit inside guest-only 1 GiB LUKS2 `payment-disk.img` (`sh.regents.cloak.paydisk`). Keys/notes never leave Linux guest. 30-day protocol expiry protected by `ExpiryGuard` (10d/5d/2d/24h macOS alerts + optional auto-withdraw at day 27). | `vsock:8021` → `cloak-pay` (`ethereum/zkapi` `cda02d83`, vault `0x4386FDbd...`) + `zkapi-walletd` (`20aa542a`) + 4 SHA-256-verified proving keys (13.7 MB). `Payer.swift`, `PayQueue.swift` |

### Smart Private Router & Failover (`SmartPrivateRouter.swift`)
- Opt-in **Smart Private Cloud failover** for Connected Apps tracks live runtime health and cooldowns (`SmartRouterHealthTracker`) on `429` rate limits, `5xx` outages, and depleted balances.
- Strictly enforces `SecurityProfile`: never crosses out of `Local Mac only` or `zkAPI only`, and **never** leaves `Local ($0)` when an app's primary rail is local (`Door.swift` only invokes failover when `primary.isCloud == true`).

---

## 3. Wallets, Cross-Rail Bridging (Relay.link + CCTP V2) & `.cloakvault` Recovery

- **Dedicated Per-Network Self-Custodial Wallets:** Separate EVM keys for **Arc (`sh.regents.cloak.arc-wallet`, Chain `5042`)**, **Venice Base (`sh.regents.cloak.venice-wallet`, Chain `8453`)**, and **Boundless Tempo (`sh.regents.cloak.wallet`, Chain `4217`)**, plus the guest-only LUKS2 **zkAPI Ethereum Mainnet** wallet — preventing cross-chain address linkability.
- **Arc USDC & Circle CCTP V2 (`ArcWallet.swift`, `ArcMode.swift`, `ArcWalletSection.swift`):** Native USDC gas on Arc Mainnet (`5042`, Circle domain `26`) with direct Circle CCTP V2 burn/attestation/mint (`circle_cctp_burn`, `circle_cctp_attestation`, `circle_cctp_mint`) between Arc and Base (`8453`, domain `6`).
- **Cross-Rail Bridge via Relay.link (`CrossRailBridge.swift`, `CrossRailBridgeSheet.swift`, `guest/sender/src/relay.rs`):**
  - Bridges all **12 directed pairs** across Arc USDC, Venice Base USDC, Boundless Tempo `USDC.e`, and zkAPI Ethereum ETH (via Tor Transfer deposit handoff into `payer.quoteTransfer`) in ~1–5 seconds.
  - **Zero arbitrary calldata execution:** Never signs opaque calldata from Relay API responses. Locally validates `eth_chainId`, preserves gas reserves, locally ABI-encodes Tempo TIP-20 `transfer(...)`, and locally constructs Base EIP-712 `ReceiveWithAuthorization` (gasless EIP-3009 — `$0` Base ETH needed), backed by a persistent `0600` settlement journal.
- **Portable Recovery Vault (`WalletRecoveryVault.swift`, `WalletRecoverySheet.swift`):** Exports/imports self-custodial EVM keys (`venice`, `tempo`, `arc`) as `.cloakvault` (`0600`) encrypted with **PBKDF2-HMAC-SHA512 (600,000 rounds)** + **ChaChaPoly** with versioned AAD (`format | version | kdf | rounds | salt`). Never includes chats, prompts, API keys, or spend history.
- **Unified Balance & On-Ramp (`UnifiedBalanceSummary.swift`, `UnifiedBalanceCard.swift`, `OnRamp.swift`):** Single cross-rail balance summary in menu bar + Funds sheet, plus optional non-custodial Card / Apple Pay checkout (`Base USDC` / `Ethereum ETH`).

---

## 4. CloakDoor (`127.0.0.1:8742`), Universal Privacy Shield & Spend Guardrails

### 4.1 Localhost Dual-Protocol AI Gateway (`app/Sources/CloakDoor/`)
- `Network.framework` `NWListener` bound strictly to `127.0.0.1:<doorPort>` (`acceptLocalOnly = true`), rejecting cross-site browser `Origin` / `Sec-Fetch-Site` headers.
- Speaks both **Anthropic Messages (`POST /v1/messages`, `Anthropic.swift`)** and **OpenAI Chat Completions (`POST /v1/chat/completions`, `GET /v1/models`)**, with streaming SSE (buffered per turn for alias restoration), tool calls, and automatic Claude model alias mapping (`Boundless · Tempo` and `zkAPI Anon` serve real Anthropic Claude models; `Local ($0)`, `NEAR TEE`, and `Venice` map Claude aliases to the rail's active open-weight model).
- **Hard request bounds:** `8 MiB` max HTTP body (`HTTP 413`), `4,096` max messages, `8 MiB` max rewritten transcript, `256`-byte max model ID.
- **1-Click Coding-Agent Auto-Detection & Reversible Wiring (`LocalToolDetector.swift`, `AgentAutoWirer.swift`):**
  - Detects and reversibly wires (saving `0600` backups in `~/.cloak/agent-backups/`) **12 coding agents / IDEs**: **Claude Code** (`~/.claude/settings.json`), **Codex** (`~/.codex/config.toml`), **Grok Build** (CLI `grok`/`grok-build`/`cursor` + `.app` bundles → `~/.cloak/agents/grok-build.env`), **OpenCode** (`~/.config/opencode/opencode.json`), **Goose** (`~/.config/goose/config.yaml`), **Prime Agent** (`~/.prime/agent/models.json`), **`fx` (Vercel Labs)** (`~/.fx/settings.json` + `~/.cloak/agents/fx.env`), **Hermes**, **Aider**, **Cline**, **Continue**, and **Zed**.
  - **Stdio MCP Privacy Firewall (`MCPPrivacyProxy.swift`, `cloak mcp-proxy`):** Transparent newline-delimited JSON-RPC 2.0 firewall wrapping any local stdio MCP server — hard-blocks secrets in outbound `tools/call` arguments (`-32001`), scrubs secrets from untrusted MCP tool responses (`-32003` fail-closed fallback), enforces `--read-only` / `--allow-tools` / `--deny-tools` (`-32002`), supports optional `--mask-entities`, writes `0600` redacted JSONL audit logs (`mcp-audit.jsonl`), and prints drop-in JSON snippets (`--print-config`).
  - **Terminal Secret Scanner & Git Pre-Commit Hook (`ScrubEngine.swift`, `cloak scrub`):** Pipes stdin/files through `PrivacyShield` (`--mask-entities`), checks files or staged Git diffs (`--check`, `--staged`, exiting `2` on hit without echoing raw secrets), and installs reversible `.git/hooks/pre-commit` checks (`--install-hook`).
  - Supports 1-click **Test Connection** without spending cloud tokens, per-app bearer keys (`cloak-<64 hex>`, only SHA-256 stored), per-app rail overrides, and live menu-bar traffic indicator (`CloakMenuStatus.swift`).

### 4.2 Universal Privacy Shield & Audit Receipts
- **Secret Tripwire + Interactive HUD (`PrivacyShield.swift`, `PrivacyTripwireHUD.swift`):** Scans all outbound messages, tool definitions, and tool results for API keys, private keys, mnemonics, JWTs, bearer tokens, and AWS/Stripe/GitHub/database credentials; pauses send and pops an interactive Tripwire HUD (`Redact & Send`, `Cancel`, `Allow Once`) before any cloud call or payment executes.
- **Reversible Alias Masking:** Masks user-defined Private/Project Terms and detected PII entities into deterministic aliases before outbound send and restores them in streaming/final prose — **structurally never rehydrating aliases inside `tool_calls` arguments** so secrets cannot leak into shell/file executions.
- **Opt-In On-Device Neural PII (`NeuralPIIDetector.swift`, `NewmeanPII` `6e0d1376`):** 12.1 MB on-device NER model with curated `developerAllowList` (so `Swift`, `Ethereum`, `Claude`, `Grok Build`, `Prime Agent`, etc. aren't over-redacted). Automatically skipped on `Local ($0)`. **Fails closed by default** on inspection errors; users can explicitly opt into **Degraded (regex-only)** mode, which tags responses with the HTTP response header `X-Cloak-Privacy-Mode: degraded-regex-only`.
- **Clipboard Secret Guard (`ClipboardSecretGuard.swift`):** Strictly opt-in macOS clipboard monitor alerting when raw secrets are copied.
- **Request Inspector & Redacted Cloud Audit Receipts (`CloudRequestInspector.swift`, `CloudReceiptBundle.swift`):** Inspect exact Original vs. Sent diffs for recent requests and export tamper-evident SHA-256-fingerprinted `0600` JSON audit receipts that structurally omit raw PII originals, secrets, and plaintext prompts.

### 4.3 Fail-Closed Spend Guardrails (`SpendGuard.swift`)
- Configurable **per-request**, **daily**, and **calendar-month** USD caps (both global and per-app) persisted across restarts and history clears.
- **Corrupt-ledger quarantine:** If `spend-receipts.json` is corrupted or unreadable, Cloak never resets to a fresh allowance — it quarantines the raw file to a `0600` `.corrupt-*.json` backup, drops remaining allowance to `$0`, returns `HTTP 503 spend_ledger_corrupted`, and exposes explicit **Reveal Backup** / **Reset Ledger & Resume** controls.

---

## 5. Local Prompt Rewriter (`Qwen 3.5 9B`) & Detail Suggestions

- **Privacy model:** Rephrases user prose locally (`unsloth/Qwen3.5-9B-GGUF`, `Q4_K_M`, 5.69 GB, SHA-256 verified) on `cloak-rewriter-llama` before Tor/Token/zkAPI/Agent/Connected-App requests leave to reduce stylometric fingerprints. Preserves code, identifiers, paths, URLs, numbers, and exact-output constraints verbatim (`Rewrite.swift`); fails closed on error.
- **Interactive controls:** *Review before sending* / *Automatic* / *Off* (Settings → General), side-by-side `WordDiff` in `ChatView`, speculative `DetailsRow` suggestions preempted by real sends, and automatic idle VRAM unloading (`Relay.Resting`, default 15 min).

---

## 6. Tor Network, NIC-less Linux MicroVM, Cover Traffic & Local Agent Box

- **Bundled Tor (`host/Sources/CloakHost/Tor.swift`, `TorRelay.swift`):** `tor 0.4.9.16` bound to an owner-only Unix SOCKS5 socket with `IsolateSOCKSAuth` and remote DNS resolution — per-conversation circuits for Token/zkAPI/Agent, fresh circuit per fetch for Cover Traffic, and 2 separate circuits per launch for optional NEAR Tor.
- **Live Host Cover Traffic (`app/Sources/CloakSupervisor/CoverTraffic.swift`):** Fetches ~3 random HTTPS pages/min (15–30 s jitter) from 16 session-sampled URLs in `reference/cover.json` (58-URL pool) over Tor, logged to owner-only `0600` Time-Machine-excluded `cover-log.jsonl`. Toggles live with **zero Tor/VM restart**.
- **NIC-less Linux MicroVM (`host/Sources/CloakHost/Guest.swift`, `guest/image/`):** Apple `Virtualization.framework` (`VZVirtualMachine`, `VZVirtioSocketDevice`, `VZVirtioEntropyDevice`, `VZVirtioBlockDevice` for LUKS2 `payment-disk.img`; **zero `VZVirtioNetworkDevice`**). Only egress is `vsock:9050` → host Tor.
- **Local Agent Box (`guest/runner/`, `reference/wrapper/sandbox`, `CloakChat/Agent.swift`, `PiEvent.swift`):**
  - Runs `@earendil-works/pi-coding-agent@1.3.0` on `Node.js 24.22.2` inside `bubblewrap` (`--unshare-user/ipc/pid/uts/cgroup --die-with-parent`) + `torsocks` (per-conversation `IsolateSOCKSAuth`), with read-only `models.json`, `cloak-session-guard.ts`, `NVlabs/SoL-Pi` (`097fad01`, local-only `actionFusion + observationPack`), and read-only `everystate 0.4.4` on `PATH`.
  - Model calls route back over `vsock:8742` to host `CloakDoor` (Privacy Shield + local rewrite + payment). Zero access to macOS files, Local Access, or LUKS2 payment disk.
  - *Experimental branch (`experiment/fx-guest-runner`):* Prototypes replacing `Node.js + Pi + sol-pi` with statically-linked `vercel-labs/fx` (`v0.0.18`, Apache-2.0, 4.9 MB Zig binary), measured at `-45.29 MiB` (`-37.3%`) smaller `initrd.gz`, `-135.65 MiB` (`-47.6%`) less guest tmpfs RAM, and `41×` faster single-turn / `10.7×` faster tool-call latency (`guest/runner/FX_PROTOTYPE.md`).

---

## 7. Inference Serving — Darkbloom Earn & Event-Driven Background QoS

Built into Cloak (`-DDARKBLOOM` enabled by default; requires macOS 27+) via isolated `CloakDarkbloom` module (`app/Sources/CloakDarkbloom/`) + `app/Sources/RegentsCloak/Darkbloom/`:

- **Verified Control & Telemetry (`DarkbloomLive.swift`, `DarkbloomContract.swift`, `DarkbloomMode.swift`):**
  - Strictly validates `~/.darkbloom/bin/darkbloom` against Apple's Developer ID chain, identifier `io.darkbloom.provider`, Team `SLDQ2GJ6TL`, and pinned leaf cert hash (cached by `(path, inode, mtime)`).
  - Enforces `--route this-mac` and `--bind 127.0.0.1`, verifies required hardware capabilities (`apple_m5`, `mlx_nax`, `glm5_next_v1`, failing closed on unknown tags), ranks eligible models by live payout (`https://api.darkbloom.dev/v1/pricing`, `0%` platform cut), tracks settled earnings (`/control/v1/cloud`), translates micro-USD balance into private coding-prompt offsets (**Earn-to-Spend**), and streams live SSE telemetry while Settings is open.
- **Local Coding-Agent Coexistence (`DarkbloomHandoff.swift`):** Routes local CloakDoor traffic straight to Darkbloom's `--me-first` loopback server for sub-second handoff with zero duplicate model RAM, and automatically yields/resumes Darkbloom if a separate heavy built-in model would exceed safe unified RAM headroom.
- **Event-Driven Background Mac Guardrails (`ServingQoS.swift`, `DarkbloomQoSMonitor.swift`):**
  - Watches **purely event-driven macOS OS signals** even after Settings is closed (zero polling loops and **zero scheduled timers under default settings**):
    - `IOPSNotificationCreateRunLoopSource` (AC/battery plug & unplug)
    - `.NSProcessInfoPowerStateDidChange` (macOS Low Power Mode)
    - `ProcessInfo.thermalStateDidChangeNotification` (`serious`/`critical` thermal safety)
    - `NSWorkspace` wake / screen sleep / screen wake, `.NSSystemClockDidChange`, `.NSCalendarDayChanged`, and live `AppSettings` QoS policy changes
  - Computes exact next quiet-hours boundary (`nextQuietHoursBoundary`) with coalescing tolerance; performs zero HTTP/subprocess calls when Darkbloom isn't running, and one-shot `/control/v1/state` reconciliation (with `"draining"`-stop recovery) when pausing/resuming in the background.
- **Pluggable Network Catalog (`ServingNetworkDescriptor`):** `Darkbloom` (active), with `Antseed (Mac Colony)` and `Gonka` tracked as evaluating.

---

## 8. Cryptography, Post-Quantum Trust & Formal Verification (`formal/`)

- **Transport & End-to-End Encryption:**
  - NEAR AI Cloud: Hybrid post-quantum TLS 1.3 (`X25519MLKEM768` via `rustls 0.23` + `aws-lc-rs`) + enclave-pinned **E2EE v3** (`X25519` + `HKDF-SHA256` + `XChaCha20-Poly1305` with per-field AAD `UTF8("nearai-e2ee-request-v3") || 0x02 || reply_pk || 0x00 || field_label`) + Ed25519 response signature verification (`/v1/signature/{id}`).
  - Disk encryption: Owner-only (`0700` dirs, `0600` atomic writes via `Places.writeOwnerOnlyAtomically`) ChaCha20-Poly1305 for chats/agents/Tempo deposit; LUKS2 sparse image for zkAPI payment disk; PBKDF2-HMAC-SHA512 (600k) + ChaChaPoly for `.cloakvault`.
- **Post-Quantum Release Co-Signatures (`PostQuantumReleaseSignature.swift`):** Native macOS 26+ CryptoKit **FIPS 204 `ML-DSA-65`** manifest co-signatures alongside Sparkle Ed25519 (`SUPublicEDKey`) and Apple Developer ID notarization (`367G3Z7G3J`).
- **Trust & Proofs Drawer (`TrustProofsView.swift`):** Accessible from **Settings → General → Status** (and `cloak crypto-status`) to inspect live NEAR Intel TDX + NVIDIA GPU attestations, negotiated hybrid PQ TLS sessions, binary SHA-256 / Apple `CDHash` / ML-DSA-65 pins, formal proof status, and export redacted cloud audit receipts.
- **Formal Verification (`formal/check.sh`):**
  - **5 Everystate Bounded TLA+ Models (`everystate@0.4.4`, zero JVM):** `ModeIsolation.tla`, `CloakDoorFailClosed.tla`, `ZkApiExpiryGuard.tla`, `TempoChannel.tla`, and `SessionHistoryIsolation.tla` (each paired with planted-bug negative configs and JSONL trace-conformance fixtures).
  - **6 OpenShell Z3 SMT Guest Boundary Policies (`formal/policies/`):** Verifies guest egress, payment disk, wrapper mount, L4 exfiltration, and root-privilege containment against positive and unsafe candidate policies.

---

## 9. Native macOS Shell, Automation, CLI, Offline Data & Distribution

| Subsystem | Files | Details |
| :--- | :--- | :--- |
| **Menu Bar & Quick Prompt** | `Menu.swift`, `MenuPanel.swift`, `QuickPrompt.swift` | Liquid Glass `NSPanel` anchored to `NSStatusItem` with live request status, 5-step Tor/VM startup progress, Quick Draft + Search Folders toggle, mode pills, instant Cover toggle, and Carbon global hotkey (zero Accessibility permission). |
| **macOS System Services** | `CloakServicesProvider.swift` | System-wide right-click → Services actions in any macOS app: **Ask Cloak Privately**, **Scrub Secrets with Cloak**, and **Rewrite Privately with Cloak**. |
| **Shortcuts & Spotlight (`AppIntents`)** | `CloakIntents.swift` | 14 native App Intents (`StartCloak`, `PauseCloak`, `ToggleCoverTraffic`, `NewPrivateChat`, `OpenCloakFunds`, `TakeCloakTour`, `OpenCloakSettings`, `GetCloakStatus`, `IsCloakRunning`, `SwitchSecurityProfile`, `ScrubSecrets`, `OpenQuickBar`, `UnloadLocalModels`, `OpenVoiceNotes`). |
| **Control Center & Desktop Widgets** | `CloakWidgets/CloakWidgetBundle.swift`, `WidgetBridge.swift` | Non-sensitive `WidgetSnapshot` over App Group `367G3Z7G3J.sh.regents.cloak` + control-only `cloak://action/<cmd>` deep links (never prompt text or secrets). |
| **CLI & AppleScript** | `app/Sources/cloak/Cloak.swift`, `MCPProxyCommand.swift`, `ScrubCommand.swift`, `Scripting.swift`, `app/RegentsCloak.sdef` | 11 subcommands (`status`, `start`, `pause`, `resume`, `stop`, `verify`, `doctor`, `verify-release`, `crypto-status`, `scrub`, `mcp-proxy`) over owner-only Unix socket `control/cloak.sock` and local `PrivacyShield`. |
| **Progressive Offline Data** | `OfflineDatasets.swift`, `OfflineDataManager.swift` | Resumable Minimum → Maximum downloads for **Kiwix Library** (`174 MB → 61 GB`), **DevDocs** (`15 MB → 240 MB`, linkable to Local Mode), **CourtListener Bulk Data** (`540 KB → 58.3 GB`), **PubMed Central Open Access** (anonymous S3), and **Tinfoil Kit**. |
| **Signed Releases, Sparkle & Homebrew** | `Updates.swift`, `ReleaseVerification.swift`, `app/release.sh`, `app/publish.sh` | Developer ID signed (`367G3Z7G3J`), hardened runtime, notarized & stapled DMGs (~26 MB), EdDSA-signed Sparkle 2 (`2.8.1`) feed (`appcast.xml`) with LZMA binary deltas, `SHA256SUMS.txt` + `checksums.json`, and official Homebrew Cask (`brew install --cask regents-ai/tap/regents-cloak`, which also links `cloak` onto `PATH`). |
