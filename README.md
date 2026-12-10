<p>
  <img src="docs/media/cloak-crown.gif" width="120" height="120" alt="Regents Cloak" />
</p>

# Regents Cloak

[![Latest Release](https://img.shields.io/github/v/release/regents-ai/cloak?label=release)](https://github.com/regents-ai/cloak/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**Regents Cloak** is a free, open-source (MIT) desktop app for private local and cloud AI — native SwiftUI on **macOS** (Apple Silicon `vmlx-swift` MLX, `nanoattention`, and Metal `llama.cpp` + `libmtmd` vision) and shared-Rust **Tauri v2** desktop shells for **Windows 11** and **Linux** (`core/crates/{cloak-core,cloak-door,cloak-cli,cloak-ffi}`). Route Claude Code, Codex, Grok Build, OpenCode, Goose, Pi, Antigravity, and any OpenAI/Anthropic coding agent through a localhost secret-redaction gateway (`CloakDoor`, `127.0.0.1:8742`), or step up to hardware-attested TEE, Tor, and zkAPI cloud rails behind an enforceable 3-tier **Security Profile**.

[Website](https://regents.sh/cloak) · [Pricing](https://regents.sh/pricing) · [Claude Code Quickstart](https://regents.sh/docs/cloak/claude-code) · [Reference Docs](https://regents.sh/docs/cloak/reference) · [Releases](https://github.com/regents-ai/cloak/releases) · [Changelog](CHANGELOG.md)

![Regents Cloak](docs/media/cloak-hero.jpg)

> **Release & audit status (`0.9.3 Beta`, build `553`):**
> - **macOS (`0.9.3-553` — live):** Signed, Apple-notarized, and stapled `.dmg` (~73 MB base download with 3 SHA-256-pinned on-demand runtime packs) published on [GitHub Releases](https://github.com/regents-ai/cloak/releases/latest), Sparkle auto-update (`appcast.xml` with LZMA deltas), and Homebrew.
> - **Windows & Linux (`main` parity — prerelease track):** Shared Rust core + Tauri v2 shells (`windows/`), Windows Hyper-V `amd64` guest, and Linux `.deb`/`.rpm`/`.AppImage` (`glibc <= 2.39`, `bubblewrap`/Landlock, `systemd --user`) are merged and CI-verified on `main`; Windows/Linux `0.9.1 Beta` prereleases track separately from the macOS `Latest` feed (`windows-0.7.3-beta.1` currently published).
> - **Security & beta notice:** Regents Cloak is **beta software** and has not yet undergone an independent third-party security audit. Formal verification (`formal/`) runs **19 Everystate TLA+ models (89 configs)** and **6 decisive OpenShell Z3 containment checks** during development/CI (not at runtime and not a substitute for an external audit). Keep wallet balances small, back up or withdraw funds before wiping your machine, and read [Wallet Security, Recovery & 30-Day zkAPI Limit](docs/wallet-security.md) ([web copy](https://regents.sh/docs/cloak/wallets)).

## Install

### macOS (Apple Silicon, macOS 26+; macOS 27+ for optional Darkbloom Earn)

**Homebrew (installs `Cloak.app` and puts `cloak` CLI on `PATH`):**

```sh
brew install --cask regents-ai/tap/regents-cloak
```

**Or download the DMG directly:** grab `Regents-Cloak-0.9.3-553.dmg` (~73 MB) from [regents.sh/cloak/download/mac](https://regents.sh/cloak/download/mac) or [GitHub Releases](https://github.com/regents-ai/cloak/releases/latest), drag **Cloak** into `/Applications`, and open it.

**Four SHA-256-pinned on-demand runtime packs** download only when needed and are verified against Cloak's Apple-notarized `manifest.json` (with automatic stale-pin `"Update required"` detection in Settings):

| Runtime Pack | Archive | Size | Role |
| --- | --- | :---: | --- |
| **Apple Silicon MLX Engine (`vmlx`)** | `Cloak-Runtime-vmlx-*.tar.gz` | ~22 MB | Apple-notarized pure-Swift MLX + vision worker (`cloak-worker-vmlx`) |
| **Sealed Linux MicroVM (`linux_vm`)** | `Cloak-Runtime-linux-vm-*.tar.gz` | ~134 MB | Ephemeral NIC-less arm64 Linux kernel + initramfs for Tor-routed zkAPI, Private Cloud over Tor, and Sealed Agent Box |
| **Privacy Pools v2 Runtime (`anon_funds_ppv2`)** | `Cloak-Runtime-anon-funds-ppv2-*.tar.gz` | ~91 MB | Apple-notarized standalone arm64 `node` + `@0xbow/privacy-pools-v2-sdk` worker for Cloak Private Funds (never bundled inside `Cloak.app`; `PROD_EXCLUSION_OK` enforced) |
| **Zcash Shielded Worker (`anon_funds_zcash`)** | `Cloak-Runtime-anon-funds-zcash-*.tar.gz` | ~11 MB | Sandboxed Rust `cloak-zcash-wallet` worker for **Zcash Private Funds (Testnet Beta)** — isolated 24-word ZIP-32 custody, SQLCipher DB encryption, and Tor-first `lightwalletd`/`Zaino` sync (downloaded over Tor; never bundled inside `Cloak.app`) |

Verify any macOS download independently against `SHA256SUMS.txt` / `checksums.json` on GitHub Releases, [regents.sh/cloak/install#verify](https://regents.sh/cloak/install#verify), and **Settings → General → Status**:

```sh
shasum -a 256 ~/Downloads/Regents-Cloak-*.dmg
codesign -dvv --strict "/Applications/Cloak.app"
spctl --assess --type execute -vv "/Applications/Cloak.app"
```

*Signing & post-quantum status:* Published macOS releases are verified with **Apple Developer ID notarization** (`367G3Z7G3J`) and **Sparkle Ed25519 (`SUPublicEDKey`)**. Native CryptoKit **FIPS 204 `ML-DSA-65`** release co-signing (`app/pq-release-sign.swift`, `PostQuantumReleaseSignature.swift`) is implemented in the release pipeline and activates automatically once `pq_release_public_key` is provisioned in `app/release.json`.

### Windows 11 & Linux

Windows 11 (`NSIS`/`.msi` + Hyper-V `amd64` Sealed VM) and Linux (`x64` `.deb`/`.rpm`/`.AppImage`, `arm64` `.deb`/`.rpm`, `glibc <= 2.39`, Vulkan + CPU `llama-server`, `bubblewrap`/Landlock) share the Rust core (`core/`) and Tauri v2 shell (`windows/`). See [GitHub Releases](https://github.com/regents-ai/cloak/releases) for published prereleases and [docs/windows-plan.md](docs/windows-plan.md) for platform status.

## Cost & Payment Methods

Regents Cloak is `$0` (MIT open source) for Local, which runs offline on your machine with no account or subscription; optional cloud modes pay providers directly (see [regents.sh/pricing](https://regents.sh/pricing)):

| Rail / Feature | Cost | Payment method |
| --- | --- | --- |
| **Regents Cloak app & Local** | **$0** (MIT open source) | No account, no subscription, no credit card; offline once weights download |
| **NEAR AI (Hardware TEE)** | Pay-as-you-go to NEAR AI Cloud | Bring your own NEAR AI Cloud API key (`0 GB` download; 8 GB+ machine) |
| **Private Cloud · Venice AI (Private / TEE)** | Pay-as-you-go to Venice AI | Base `USDC` via HTTP `x402`, Venice DIEM/USD API key, or card / Stripe Link / Apple Pay top-up |
| **Private Cloud · Boundless + Tempo** | Pay-as-you-go to Boundless | Tempo `USDC.e` payment channels via HTTP 402 `MPP` (or Relay.link + CCTP V2 bridge) |
| **Private Cloud · Surplus Intelligence (`@AskSurplus`)** | Pay-as-you-go to Surplus | Surplus API key or keyless Base `USDC` via `x402` (`exact` or bounded Permit2 `upto`) with strict `:zdr` checks |
| **Anon Inference (`zkAPI`)** | Pay-as-you-go (actual token cost) | Reusable Ethereum Mainnet `ETH` deposit (`$5+` recommended; 30-day limit; fresh one-time ZK key per turn) |
| **Darkbloom Earn (macOS 27+)** | Earn on idle Apple Silicon (`0%` platform cut) | **My apps** (`$0`, no account) or optional **Earn** via `console.darkbloom.dev` |

## Connections (3-Tier Security Profile)

Choose your privacy posture in **Settings → General → Connections** — changes take effect immediately with no restart across Chat, Connected Apps (`CloakDoor`), Funds, Tor/VM controls, CLI, AppleScript, Widgets, and Darkbloom Earn:

| Connections | Allowed | Hard-blocked |
| --- | --- | --- |
| **Local only** | **Local** chat (`vmlx-swift` / `nanoattention` / `llama.cpp` + `libmtmd` vision / loopback `127.0.0.1` servers), Local Access, Home Base, Voice Notes, Projects, Connected Apps on **Local**, explicit model & offline dataset downloads, Darkbloom **My apps** | All cloud AI chat modes, cloud Connected Apps routes (`HTTP 403 security_profile_blocked`), cloud wallets & on-chain RPCs, optional Regents Account link, Tor/VM startup, app-attribution headers, and account-linked Darkbloom **Earn** |
| **Anon only** | Everything in **Local only** + **Anon Inference** (one-time ZK credentials) with **Tor**, **Cover Traffic**, and **Local Prompt Rewriting** locked **ON**; Connected Apps on **Local** and **Anon Inference**; Tor-locked **Cloak Private Funds** | Account-keyed NEAR AI, single-wallet linkable Venice/Boundless/Surplus rails, optional Regents Account link, direct non-Tor cloud traffic, skipping prompt rewriting, app-attribution headers, and account-linked Darkbloom **Earn** |
| **All modes** *(default)* | All Chat modes, all Connected Apps routes, every wallet in **Funds**, optional Regents Account QR link, Darkbloom **Earn**, and verified cloud integrations | Enforces per-thread mode locks, **Firewall** secret blocking & alert banner, fail-closed Neural PII & SpendLedger quarantine, Spend Guardrails, and fail-closed verification |

## How it works

Regents Cloak lives in your menu bar (or system tray on Windows/Linux) and starts paused. **Local** (`⌘1`), **NEAR AI** (`⌘2`, with Tor off), **Venice** / **Surplus** (with optional Direct HTTPS enabled), Connected Apps on **Local**, the **Quick Bar** (`⌥Space`), and the 2-ring **Radial Command Wheel** work immediately without starting the VM.

When you press **Start** (or run `cloak start`), Cloak launches bundled Tor (`0.4.9.16`), a sandboxed local prompt rewriter (`Qwen 3.5 9B`), and an ephemeral, NIC-less Linux microVM (`Virtualization.framework` on macOS arm64; Hyper-V HCS `AF_HYPERV` on Windows `amd64`). Outbound traffic from the VM (Tor-routed Private Cloud via `vsock:8020`, zkAPI via `vsock:8021`, and built-in Pi agent via `vsock:8030`) can only exit through Tor over `vsock:9050`.

- **Sealed VM RAM discipline (live-verified on Apple Silicon & Windows Hyper-V):** Boots with **`2048 MiB`** demand-paged RAM so Linux's 50%-RAM `tmpfs` ceiling (`1024 MiB`) cleanly accommodates extracting and copying the uncompressed initramfs (~285 MiB arm64) during `/init` `switch_root`, then reclaims unused pages via `VZVirtioTraditionalMemoryBalloonDevice` down to **`512 MiB`** immediately after startup verification and while idle (matched by `2048 MiB` overcommit boot / `512 MiB` idle / `256 MiB` min on Windows Hyper-V).
- **Local RAM & disk discipline:** `MemoryGovernor` enforces `2m` default idle eviction, strict heavy-model mutual exclusion, `mmap` + `q8_0` KV cache, zero-copy APFS `clonefile(2)` weight reuse from HuggingFace / LM Studio / Ollama caches, and automatic unload under macOS memory pressure.

<p>
  <img src="docs/media/cloak-startup.png" width="460" alt="Cloak 5-step verified startup checklist" />
</p>

## Modes

Each conversation locks its mode on turn 1. The **Guarantees** pill at the bottom of Chat's sidebar sums up the chat's active protections; press it for the full live list.

| Mode | Where inference runs | What leaves your machine | Payment / auth | What can still link requests |
| --- | --- | --- | --- | --- |
| **1. Local** (`⌘1`) | On-device (`vmlx-swift` MLX, `nanoattention` Zig+Metal, Metal/Vulkan/CUDA `llama.cpp` + `libmtmd` vision, or loopback `127.0.0.1` servers) | Nothing during chat once weights download | Free · no account | Nothing leaves your machine |
| **2. NEAR AI** (`⌘2`) | [NEAR AI Cloud](https://cloud.near.ai) (Confidential TEE catalog — Intel TDX + NVIDIA GPU enclaves) | Shielded prompt as written, **E2EE v4** encrypted to the verified enclave + Ed25519 `provider_tee` / `gateway` response signatures + hybrid PQ TLS (`X25519MLKEM768`, optional strict `require_pq` & Tor) | Your NEAR AI Cloud API key | Your NEAR API key identifies your NEAR account |
| **3. Private Cloud** (`⌘3`) | [Venice AI](https://venice.ai), [Boundless](https://boundless.network) + Tempo, or [Surplus Intelligence](https://surplusintelligence.ai) (`@AskSurplus`, `:zdr`) | Shielded, locally rephrased user text over per-conversation Tor circuits (or optional Direct HTTPS for Venice/Surplus); app attribution off by default | Local Base `USDC` (`x402` / Permit2 `upto`), Venice DIEM/USD key, Tempo `USDC.e` (`MPP`), or Surplus key | A reused wallet address, channel, or API key can link chats |
| **4. Anon Inference** (`⌘4`) | [Open Anonymity](https://zkapi.openanonymity.ai) (`zkAPI`) over Tor | Shielded, locally rephrased user text over per-conversation Tor circuits | Fresh one-time ZK key per turn drawn from a reusable ETH deposit — no provider account or linked API key | Prompt content, thread history, and timing can still correlate requests |
| **5. Darkbloom Earn** | On your Mac via [Darkbloom](https://darkbloom.dev) ([EigenLayer](https://eigenlayer.xyz)) | **My apps** stays on your Mac; **Earn** serves idle compute to Darkbloom | Earn payouts on idle Apple Silicon (`0%` platform cut, macOS 27+) | Linked `console.darkbloom.dev` provider account (**Earn** only) |

![Cloak Ecosystem Stack](docs/media/cloak-ecosystem-banner.png)

## Features

- **10× Local AI, Cloak Mesh & Hardware-Tiered Catalog** — 8-way parallel model downloads, single-pass GGUF metadata badges, pinned models, AEAD-encrypted KV prefix cache, macOS 15 Metal BF16 stability guard, pure-Swift MLX (`vmlx-swift` + `MLXVLM`), `nanoattention` DFlash 2, Metal/CUDA/Vulkan `llama.cpp` + `libmtmd` vision, loopback `127.0.0.1` auto-discovery (**Splash**, **TensorFold**, **mlx-serve**, **LM Studio**, **Ollama**, **Darkbloom Local**), `Cloak Mesh` SSE streaming & multi-device pairing (`handoff/`), plus `SyzygyResearch/Majorana-1` (`1.72bpw`) tracked as an `.evaluationCandidate` in the catalog.
- **Cloak Private Funds *(beta / dev-gated components)*** — Unified **EVM Shielded** and **Zcash (ZEC, Testnet Beta)** private wallet inside Settings. Privacy Pools v2 (Base, Ethereum, Sepolia) ships behind a local Beta Terms gate + on-demand Apple-notarized `anon_funds_ppv2` Runtime Pack with an interactive Pool Explorer, live privacy advisor, incremental `.state2` checkpoints, bulk-only ASP firewall over fresh per-tx Tor circuits, and per-feed Chainlink oracle heartbeats (`1h` `ETH/USD`, `24h` `USDC/USD`). **Zcash Private Funds** ([guide](docs/zcash-wallet.md)) adds an isolated 24-word ZIP-32 shielded-only wallet (`utest1…` Unified Addresses, SQLCipher DB encryption, Tor-first `lightwalletd`/`Zaino` routing, durable pre-broadcast journal + `outcomeUnknown` reconciliation, and inert plain-text memos via on-demand Pack 4 `anon_funds_zcash`; Mainnet compile-time locked until Phase 4 audit). **Honest scope:** full RAILGUN flows, `cloak-wallet-testchain`, and experimental PQ-Frames / LeanPCS prototypes remain strictly dev-gated (`-DCLOAK_SHIELDED_WALLET_DEV`, `0` symbols in production `Cloak.app`), and Cloak Private Funds still awaits live funded Sepolia/Base dry runs, physical Ledger/Trezor USB verification, and an independent external security audit.
- **Home Base, Personal Permission Center & Apple Intelligence** — Local **Private Inbox**, **Portable AI Profile** (with single-message quote verification & Review Queue), **Memory** (`USER.md`/`MEMORY.md` + Hermes sync) & **Projects** with Time Machine snapshots and encrypted v2 `.cloaklibrary` archives (interoperable macOS ↔ Windows/Linux), local `/v1/context/*` REST + Streamable HTTP MCP (`/v1/context/mcp`) governed by the floating Permission HUD (`write_drafts` + temporary inference spend caps), and opt-in on-device Apple `FoundationModels` on macOS 26+.
- **Connected Apps (`CloakDoor`), Compete on Yukon & System One** — Localhost (`127.0.0.1:8742`) gateway speaking **OpenAI** (`/v1/chat/completions`, `/v1/responses`, `/v1/embeddings`, `/v1/models`), **Anthropic** (`/v1/messages`, `/v1/messages/count_tokens`), and **System One** (`/v1/decisions`, `/v1/systemone`) with 1-Click Connect (Claude Code, Codex, Grok Build, OpenCode, Goose, Pi, Antigravity Context MCP, and more), interactive live-policy **Test Secret Block**, fail-closed **Firewall** + `NewmeanPII`, corrupt-ledger-quarantining **Spend Guardrails**, and the fail-closed **Compete on Yukon** (`mlx.fast`) idle-Mac runner tile in Connected Apps.
- **2-Ring Radial Command Wheel, Quick Bar & Direct Sentinel Feedback** — Direct destinations with 1-time arrival glow and HUD confirmation pills across all 16 radial wheel actions, global **Quick Bar** (`⌥Space`), direct redacted **Send** buttons for feedback/screenshots to Sentinel, and a user-reviewed redacted **Diagnostic Report** with zero automatic telemetry.
- **Formal Verification & Trust Proofs (`formal/`)** — **19 Everystate TLA+ state-machine models (89 configs)** with safety invariants, temporal liveness, and planted-bug checks plus **6 decisive OpenShell Z3 containment checks** (`0` undecided), surfaced in **Trust & Proofs** and `cloak trust status` / `cloak trust verify`.

## Connected Apps (`CloakDoor`) & Claude Code Quickstart

> Full step-by-step setup guide (1-Click Connect, key rotation/revocation, `ANTHROPIC_API_KEY` vs `ANTHROPIC_AUTH_TOKEN`, Claude model alias mapping, `curl` & Firewall tests, and `cloak` CLI): **[regents.sh/docs/cloak/claude-code](https://regents.sh/docs/cloak/claude-code)**.

1. Keep `Cloak.app` running in your menu bar and open **Settings → Connected Apps**.
2. Click **Connect** next to **Claude Code** (or **Connect App… → Create Key** for a one-time `cloak-<64 hex>` key).
3. Click **Rules…** next to an app to pick its route under **Run with**, its **Model override**, or its **Spending Limits**. **Backup provider** never moves an app off **Local**.

**Claude Code (Anthropic Messages API):**

```sh
# Use ANTHROPIC_AUTH_TOKEN instead of ANTHROPIC_API_KEY if you have an existing claude.ai OAuth login
ANTHROPIC_BASE_URL=http://127.0.0.1:8742 \
ANTHROPIC_API_KEY=<cloak-app-key> \
CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 \
claude
```

**OpenAI-compatible clients (`Codex`, `Grok Build`, `OpenCode`, `Goose`, `Pi`, `Hermes`, `Cline`, `Aider`, SDKs):**

```sh
curl http://127.0.0.1:8742/v1/chat/completions \
  -H "Authorization: Bearer <cloak-app-key>" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "anthropic/claude-sonnet-4-6",
    "messages": [{"role": "user", "content": "Review PR #418 for edge cases."}]
  }'
```

**CloakDoor endpoints & bounds:** max request body **`8 MiB`** (`HTTP 413`), max **`4,096` messages**, buffered SSE streaming (`stream: true`), `GET /v1/models`, `POST /v1/messages`, `POST /v1/messages/count_tokens`, `POST /v1/chat/completions`, `POST /v1/responses`, `POST /v1/embeddings`, `POST /v1/decisions`, `POST /v1/systemone`, and authenticated Local Context API (`/v1/context/*` & `/v1/context/mcp`).

> **Privacy boundary:** the **Firewall** (`PrivacyShield` in shared Rust `cloak-core`/`cloak-ffi`) runs pre-send secret blocking + reversible alias masking + opt-in on-device `NewmeanPII` neural PII (**Smart masking**, 12.1 MB, SHA-256 verified; skipped on **Local**; fail-closed `503 neural_pii_unavailable` by default on cloud routes unless **Use basic checks** is selected, which tags responses `X-Cloak-Privacy-Mode: degraded-regex-only`). Local prompt rewriting paraphrases `role == "user"` prose on Tor cloud rails and is skipped on **Local** and **NEAR AI**. **Local Access** stays strictly in Local chat unless explicitly granted via the Personal Permission Center.

## Build from source

**macOS** (Apple Silicon, macOS 26+, Xcode / Swift 6.2+, Rust, Go, `uv`, Docker for Linux guest, optional standalone arm64 `node` for Pack 3):

```sh
uv run scripts/fetch_sources.py
llama-worker/install.sh
vmlx-worker/install.sh
guest/build.sh
host/build.sh
./scripts/build_cloak_ffi.sh release
app/build.sh
swift test --package-path app
```

**Shared Rust Core, Gates & Windows/Linux Tauri v2:**

```sh
cargo test --manifest-path core/Cargo.toml --workspace --all-targets
python3 scripts/check_budgets.py
python3 scripts/bench_memory.py --smoke
./formal/check.sh --require-prover
```

## Docs & Feedback

- **Claude Code & CloakDoor Quickstart:** [regents.sh/docs/cloak/claude-code](https://regents.sh/docs/cloak/claude-code)
- **Privacy Pools v2 Guide:** [regents.sh/cloak/guides](https://regents.sh/cloak/guides)
- **Pricing & Payment Methods:** [regents.sh/pricing](https://regents.sh/pricing)
- **Wallet security & recovery (30-day zkAPI limit):** [docs/wallet-security.md](docs/wallet-security.md) · [regents.sh/docs/cloak/wallets](https://regents.sh/docs/cloak/wallets)
- **Zcash Private Funds Wallet (Testnet Beta):** [docs/zcash-wallet.md](docs/zcash-wallet.md) · [Testnet QA Guide](docs/zcash-testnet-qa.md)
- **Architecture & codebase map:** [docs/tech-stack.md](docs/tech-stack.md) · **Formal proofs:** [formal/README.md](formal/README.md) · **Windows/Linux parity:** [docs/windows-plan.md](docs/windows-plan.md) · **Integrations:** [INTEGRATIONS.md](INTEGRATIONS.md) · **Runbook:** [docs/dev-runbook.md](docs/dev-runbook.md) · **Licenses:** [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)
- **Issues & feedback:** [GitHub Issues](https://github.com/regents-ai/cloak/issues) · [Patchbay](https://regents.sh/patchbay/cloak) · [@regents_sh](https://x.com/regents_sh) · [build@regents.sh](mailto:build@regents.sh)
