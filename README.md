<p>
  <img src="docs/media/cloak-crown.gif" width="120" height="120" alt="Regents Cloak" />
</p>

# Regents Cloak

[![Latest Release](https://img.shields.io/github/v/release/regents-ai/cloak?label=release)](https://github.com/regents-ai/cloak/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**Regents Cloak** is a free, open-source (MIT) desktop app for private local and cloud AI — native SwiftUI on **macOS** (Apple Silicon `vmlx-swift` MLX, `nanoattention`, and Metal `llama.cpp` + `libmtmd` vision) and shared-Rust **Tauri v2** desktop shells for **Windows 11** and **Linux** (`core/crates/{cloak-core,cloak-door,cloak-cli,cloak-ffi}`). Route Claude Code, Codex, Grok Build, OpenCode, Goose, Pi, Antigravity, and any OpenAI/Anthropic coding agent through a localhost secret-redaction gateway (Cloak Incognito, `127.0.0.1:8742`), or step up to hardware-attested TEE, Tor, and zkAPI cloud rails behind an enforceable 3-tier **Security Profile**.

[Website](https://regents.sh/cloak) · [Pricing](https://regents.sh/pricing) · [Claude Code Quickstart](https://regents.sh/docs/cloak/claude-code) · [Reference Docs](https://regents.sh/docs/cloak/reference) · [Releases](https://github.com/regents-ai/cloak/releases) · [Changelog](CHANGELOG.md)

![Regents Cloak](docs/media/cloak-hero.jpg)

> **Desktop releases**
> - **macOS** synchronized **0.11.7 (Stable + Beta)** supersedes `0.11.6 (1634)` (hover-only Sphere Gallery cards with blue pinned corner notch, `Pinned`-only sidebar with blue notification dot, updated Antseed Colony & Pearl inference copy, and UI polish) atop with 19 pre-GPUI freeze lanes across **Pearl 10x**, **Antseed 10x**, **NEAR AI 10x**, **Venice 10x**, **Malibu 10x**, **Arkhai SCM 10x**, **Bio & Molecule 10x**, **Aztec/zk.money** Revolut zkTLS handoff, **Tacit/STARFISH 10x**, **Arcium Blackthorn**, **MegaETH Gray.ai**, **Monerium SEPA/EURe**, **Gnosis VPN**, **SIWA MCP**, **Taskmarket Visa TAP**, **Work → Visa**, **RAILGUN/PPv2** hardening (`21` Lean 4 theorems), uncensored model filter, feedback alerts, and 14 patched CVEs (`165` MCP tools / `23` domains, `22` routes, `50` Everystate TLA+ models / `233` configs). Spotlight integrations: Darkbloom, Antseed, Pearl, Taskmarket, Yukon, POIDH, NEAR, Venice, Zcash, RAILGUN, Zama, and Surplus. Mainnet locks remain active on Aztec, PQAI, SEAL, Tacit, Zama, and Zcash previews.
> - **Upgrading from 0.10.8 (774), 0.10.10 (919), or 0.11.0 (1188)?** In **All modes**, choose **Check for Updates…** in the Cloak menu. See [Mac update instructions](docs/release.md#updating-cloak-on-macos) for offline installation and future previews.
> - **Windows 11** tracks synchronized **0.11.6** source (published Setup and MSI prerelease installers remain on their latest live [GitHub release](https://github.com/regents-ai/cloak/releases) tag, signed for in-app updates via `windows/beta-update.json`, until `windows-0.11.6` publishes).
> - **Linux** tracks synchronized **0.11.6** source (published DEB/RPM for x64/ARM64 and x64 AppImage prerelease installers remain on their latest live [GitHub release](https://github.com/regents-ai/cloak/releases) tag until `linux-0.11.6` publishes).
> - **Common Desktop Release Contract (macOS, Windows 11 & Linux):** Cloak is built as one cross-platform desktop product over shared Rust crates (`cloak-core`, `cloak-door`, `cloak-cli`, `cloak-ffi`), with each platform's release tag and verified capabilities tracked independently in `reference/capability-manifest.v1.json`. Hardware- or OS-bound exceptions (e.g., Apple Silicon MLX / `Virtualization.framework` vs. Windows Hyper-V / AppContainer vs. Linux `bubblewrap` / Landlock) are labeled per OS rather than claimed equivalent. Check your platform's exact release tag before relying on unreleased `main` commits in [CHANGELOG.md](CHANGELOG.md).
> - **Security & beta notice:** Regents Cloak is **beta software** and has not yet undergone an independent third-party security audit. Formal verification (`formal/`) runs **50 Everystate TLA+ models (233 configs)**, **6 decisive OpenShell Z3 containment checks**, and **21 Lean 4 `CloakPPv2` theorems (`0` `sorryAx`)** during development/CI (not at runtime and not a substitute for an external audit). Keep wallet balances small, back up or withdraw funds before wiping your machine, and read [Wallet Security, Recovery & 30-Day zkAPI Limit](docs/wallet-security.md) ([web copy](https://regents.sh/docs/cloak/wallets)).

## Install

### macOS (Apple Silicon, macOS 26+; macOS 27+ for optional Darkbloom Earn)

**[Mac 0.11.6 (Stable + Beta)](https://github.com/regents-ai/cloak/releases)** is the synchronized source release line (published installers live on [GitHub Releases](https://github.com/regents-ai/cloak/releases); keep your preferred channel).

**Update Cloak on Mac.** In **All modes**, choose **Check for Updates…** in the Cloak menu (or **Settings → General → Check Now**).
- Choose **Install Update**, then **Install and Relaunch**. Confirm **0.11.6** in **Settings → General** (once the notarized `0.11.6` cut publishes; prior live Stable/Beta is `0.11.5 (1517)`).
- If a skipped release does not reappear, use the signed disk image below.

**Update channels.** Under **Settings → General → Update Channel**, choose **Beta** for previews or **Stable** for public releases. Changing channels won’t downgrade Cloak.

**Homebrew** installs 0.11.1 (1277) and puts the `cloak` CLI on `PATH`.

```sh
brew install --cask regents-ai/tap/regents-cloak
```

**Manual installation.** Download [`Regents-Cloak-0.11.1-1277.dmg`](https://github.com/regents-ai/cloak/releases/download/0.11.1-1277/Regents-Cloak-0.11.1-1277.dmg) and [SHA256SUMS.txt](https://github.com/regents-ai/cloak/releases/download/0.11.1-1277/SHA256SUMS.txt) on a connected Mac. Transfer both files if needed. Verify the image before opening it. Quit Cloak, copy it to Applications, then reopen it.

**Offline installation.** **Local only** and **Anon only** pause in-app update checks. To keep your connection profile, transfer the disk image and checksum from a connected Mac and verify the image before opening it. **Strict Offline Session** behavior is release-specific: `0.10.x` Stable kept it separate from Sparkle checks in **All modes**, whereas `0.11.0` Beta (`app/Sources/RegentsCloak/Updates.swift`) explicitly pauses clearnet update checks while Strict Offline Session is enforced (see `reference/capability-manifest.v1.json`).

**Five SHA-256-pinned on-demand runtime packs** (4 core + Apple-notarized **Zcash Testnet Beta**) download only when needed — with full clickable GitHub source URLs shown inline — and are verified against Cloak's Apple-notarized `manifest.json` (with automatic stale-pin `"Update required"` detection in Settings):

| Runtime Pack | Archive | Size | Role |
| --- | --- | :---: | --- |
| **Apple Silicon MLX Engine (`vmlx`)** | `Cloak-Runtime-vmlx-*.tar.gz` | ~22 MB | Apple-notarized pure-Swift MLX + vision worker (`cloak-worker-vmlx`) |
| **Sealed Linux MicroVM (`linux_vm`)** | `Cloak-Runtime-linux-vm-*.tar.gz` | ~134 MB | Ephemeral NIC-less arm64 Linux kernel + initramfs for Tor-routed zkAPI, Private Cloud over Tor, and Sealed Agent Box |
| **Privacy Pools v2 Runtime (`anon_funds_ppv2`)** | `Cloak-Runtime-anon-funds-ppv2-*.tar.gz` | ~91 MB | Apple-notarized standalone arm64 `node` + `@0xbow/privacy-pools-v2-sdk` worker for Cloak Private Funds (never bundled inside `Cloak.app`; `PROD_EXCLUSION_OK` enforced) |
| **Zcash Shielded Wallet Runtime (`anon_funds_zcash`)** | `Cloak-Runtime-anon-funds-zcash-*.tar.gz` | ~6 MB | Apple-notarized standalone arm64 Rust Zcash worker (`cloak-zcash-wallet`, isolated 24-word ZIP-32 custody, SQLCipher + Orchard/Sapling) downloaded inline over Tor for **Zcash Private Funds (Testnet Beta)** (never bundled inside `Cloak.app`) |
| **Orbio Incognito Runtime (`orbio_incognito`)** | `Cloak-Runtime-orbio-incognito-*.tar.gz` | ~44 MB | Apple-notarized sandboxed zero-network worker for attested Orbio Incognito E2EE inference (never bundled inside `Cloak.app`; `PROD_EXCLUSION_OK` enforced) |

Match the image to `SHA256SUMS.txt` for your exact release. The example uses the versioned 1277 disk image. After installation, compare **Fingerprint** and **Apple Signature** in **Settings → Status & Proofs** with the app binary hash and CDHash in that release’s `checksums.json`.

```sh
dmg="$HOME/Downloads/Regents-Cloak-0.11.1-1277.dmg"
shasum -a 256 "$dmg"
codesign --verify --strict --verbose=2 "$dmg"
codesign -dvv "$dmg"
spctl --assess --type open --context context:primary-signature -vv "$dmg"
# After installation
codesign --verify --deep --strict --verbose=2 "/Applications/Cloak.app"
codesign -dvv "/Applications/Cloak.app"
spctl --assess --type execute -vv "/Applications/Cloak.app"
```

Both the DMG and `Cloak.app` are signed with Apple Developer ID (team `367G3Z7G3J`) and notarized. Sparkle verifies update signatures with Ed25519. A separate ML-DSA-65 signature on checksum files is optional and inactive for builds 774 and 878.

### Windows 11 & Linux

Choose Setup or MSI from [Windows 0.11.1 Beta](https://github.com/regents-ai/cloak/releases/tag/windows-0.11.1). On Linux, select the [0.11.1 Beta package](https://github.com/regents-ai/cloak/releases/tag/linux-0.11.1) for your processor. Quit Cloak and install the DEB or RPM with your package manager. For the x64 AppImage, save the new file separately. In its file properties, allow it to run as a program. Keep the previous copy until the new one opens. Reopen the old copy if needed.

For current per-platform capabilities and status tiers, see [reference/capability-manifest.v1.json](reference/capability-manifest.v1.json) and [GitHub Releases](https://github.com/regents-ai/cloak/releases) (the original `2026-12-07` Phase 1–4 architecture plan is preserved as a historical snapshot in [docs/windows-plan.md](docs/windows-plan.md)).

## Cost & Payment Methods

Regents Cloak is `$0` (MIT open source) for Local, which runs offline on your machine with no account or subscription; optional cloud modes pay providers directly (see [regents.sh/pricing](https://regents.sh/pricing)):

| Rail / Feature | Cost | Payment method |
| --- | --- | --- |
| **Regents Cloak app & Local** | **$0** (MIT open source) | No account, no subscription, no credit card; offline once weights download |
| **NEAR AI (Hardware TEE)** | Pay-as-you-go to NEAR AI Cloud | Bring your own NEAR AI Cloud API key (`0 GB` download; 8 GB+ machine) |
| **Private Cloud · Venice AI (Private / TEE)** | Pay-as-you-go to Venice AI | Base `USDC` via HTTP `x402`, Venice DIEM/USD API key, or card / Stripe Link / Apple Pay top-up |
| **Private Cloud · Boundless + Tempo** | Pay-as-you-go to Boundless | Tempo `USDC.e` payment channels via HTTP 402 `MPP` (or Relay.link + CCTP V2 bridge) |
| **Private Cloud · Boundless x402** *(core + Door only, no app UI yet, preview access may be limited, not released)* | Pay-per-request to Boundless | Base `USDC` via `x402` v2 (`upto` Permit2 first, then `exact`); unused funds are refunded; shares the Surplus Base wallet |
| **Private Cloud · Surplus Intelligence (`@AskSurplus`)** | Pay-as-you-go to Surplus | Surplus API key or keyless Base `USDC` via `x402` (`exact` or bounded Permit2 `upto`) with strict `:zdr` checks |
| **Anon Inference (`zkAPI`)** | Pay-as-you-go (actual token cost) | Reusable Ethereum Mainnet `ETH` deposit (`$5+` recommended; 30-day limit; fresh one-time ZK key per turn) |
| **Darkbloom Earn (macOS 27+)** | Earn on idle Apple Silicon (`0%` platform cut) | **My apps** (`$0`, no account) or optional **Earn** via `console.darkbloom.dev` |

## Connections (3-Tier Security Profile)

Choose your privacy posture in **Settings → General → Connections** — changes take effect immediately with no restart across Chat, Connected Apps (Cloak Incognito), Funds, Tor/VM controls, CLI, AppleScript, Widgets, and Darkbloom Earn:

| Connections | Allowed | Hard-blocked |
| --- | --- | --- |
| **Local only** | **Local** chat (`vmlx-swift` / `nanoattention` / `llama.cpp` + `libmtmd` vision / loopback `127.0.0.1` servers), Local Access, Home Base, Voice Notes, Projects, Connected Apps on **Local**, explicit model & offline dataset downloads, Darkbloom **My apps** | All cloud AI chat modes, cloud Connected Apps routes (`HTTP 403 security_profile_blocked`), cloud wallets & on-chain RPCs, optional Regents Account link, Tor/VM startup, app-attribution headers, and account-linked Darkbloom **Earn** |
| **Anon only** | Everything in **Local only** + **Anon Inference** (one-time ZK credentials) with **Tor**, **Cover Traffic**, and **Local Prompt Rewriting** locked **ON**; Connected Apps on **Local** and **Anon Inference**; Tor-locked **Cloak Private Funds** | Account-keyed NEAR AI, single-wallet linkable Venice/Boundless/Surplus rails, optional Regents Account link, direct non-Tor cloud traffic, skipping prompt rewriting, app-attribution headers, and account-linked Darkbloom **Earn** |
| **All modes** *(default)* | All Chat modes, all Connected Apps routes, every wallet in **Funds**, optional Regents Account QR link, Darkbloom **Earn**, and verified cloud integrations | Enforces per-thread mode locks, **Firewall** secret blocking & alert banner, Neural PII protection (blocks on error) & SpendLedger quarantine, Spend Guardrails, and strict verification (blocks unverified files) |

## How it works

Regents Cloak lives in your menu bar (or system tray on Windows/Linux) and starts paused. **Local** (`⌘1`), **NEAR AI** (`⌘2`, with Tor off), **Venice** / **Surplus** (with optional Direct HTTPS enabled), Connected Apps on **Local**, the **Quick Bar** (`⌥Space`), and the 2-ring **Radial Command Wheel** work immediately without starting the VM.

When you press **Start** (or run `cloak start`), Cloak launches bundled Tor (`0.4.9.16`), a sandboxed local prompt rewriter (`Qwen 3.5 9B`), and an ephemeral, NIC-less Linux microVM (`Virtualization.framework` on macOS arm64; Hyper-V HCS `AF_HYPERV` on Windows `amd64`). Outbound traffic from the VM (Tor-routed Private Cloud via `vsock:8020`, zkAPI via `vsock:8021`, and built-in Pi agent via `vsock:8030`) can only exit through Tor over `vsock:9050`.

- **Sealed VM RAM discipline (Apple Silicon and Windows Hyper-V):** Boots with **`2048 MiB`** demand-paged RAM so Linux's 50%-RAM `tmpfs` ceiling (`1024 MiB`) cleanly accommodates extracting and copying the uncompressed initramfs (~285 MiB arm64) during `/init` `switch_root`, then reclaims unused pages via `VZVirtioTraditionalMemoryBalloonDevice` down to **`512 MiB`** immediately after startup verification and while idle (matched by `2048 MiB` overcommit boot / `512 MiB` idle / `256 MiB` min on Windows Hyper-V).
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

- **Best Local Models, Model Swarm (`OpenFace v0.4.0`), `managedMlxServe`, marimo Notebooks & Consolidated Benchmarks FFI** — Hardware-matched **Best Local Models** onboarding (`Qwen4-35B-A3B` Everyday MoE, `Inkling 2 Mini`, `Qwen 3.8 Flash Next`), Local Model Studio (bounded HTTP `Range` Hugging Face inspection, Pareto GGUF ranking, side-by-side pinning & evals, Apple Silicon QLoRA planner, scrubbed JSONL data recipes), **Stage 1B `managedMlxServe`** opt-in Apple Silicon MLX engine selector across Chat, Cloak Incognito, and Quick Bar (strict binding engine selection with zero silent fallback; default remains `vmlx-worker`; signed pack binary awaits release staging), **Model Swarm** (`OpenFace v0.4.0` Wave B2 + Pirate Face Spotlight with Tor `.onion` snapshots, HF cache export, CoW cross-seeding, official-org & typosquat guards, selective quant binding, and confined P2P seeding on macOS/Linux/Windows AppContainer), **marimo Notebooks** (`Local → Files → Notebooks`, `SourceOnly` default, `.ipynb` importer, LCS inline diffs, and `BioEmu2-MLX` starter on macOS), **Cloak Local Benchmarks V1** (`Local → Benchmarks` + cross-platform `cloak bench` CLI backed by shared Rust `cloak-core::benchmarks` via `cloak-ffi`, running 100% offline loopback `speed-mem-v1` & 12-case `tool-call-v1` suites with automatic secret/path/IP blocking sanitizer, Ed25519 `cloak-bench/1` receipts, and opt-in `PrivateCloud`-only submission), 8-way parallel downloads, AEAD-encrypted KV prefix cache, pure-Swift MLX (`vmlx-swift` + `MLXVLM`), `nanoattention` DFlash 2, Metal/CUDA/Vulkan `llama.cpp` + `libmtmd` vision, loopback `127.0.0.1` auto-discovery, and `Cloak Mesh` SSE streaming & mobile companion pairing (`handoff/`).
- **23 Inference Routes (`1` Local + `22` Cloud Routes across `21` Cloud Provider Groups)** — Unified provider catalog (`reference/provider-catalog.v1.json`, `reference/capability-manifest.v1.json`), responsive 4-column **Cloud Providers** gallery with multi-type notch filters (`Private Cloud`, `ZK`, `Direct`, `Gateway`), real company marks (`ProviderMarks` / `ProviderLogos`) + circle-framed ETH mark for `zkAPI`, and 2-part Chat Provider + Model picker covering **Local AI**, **Anon Inference (`zkAPI`)**, **NEAR AI TEE** (10x E2EE v4 & sanitizer), **Arcium Blackthorn**, **MegaETH Gray.ai** (Intel TDX zero-retention gateway, `gCREDIT`, Cloud & Work supplier validator), **Phala ACI TEE**, **Orbio Suite** (`Incognito` E2EE + `Gateway`, sealed PKCE), **Chutes (`SN64` standard HTTPS; `ML-KEM-768` E2EE not yet wired and blocks requests if enabled, macOS/Linux)**, **OpenGradient** (`OHTTP` + Base `$OPG` x402 + Touch ID & receipt polling), **Venice** (10x streaming & cost accounting), **Boundless (Tempo MPP)**, **Surplus (`:zdr`)**, **Pearl 10x** (`Global` / strict `Enterprise EU` / HTTPS custom residency, session spend caps, pre-send Privacy Shield preview & cost estimates, telemetry summaries, `via_tor` receipt stamping, Touch ID tool approvals), **Antseed** (Colony/marketplace routing), **Malibu** (OpenAI-compat Apple Silicon MLX network), **Prime Inference**, **OpenRouter**, **Engy (SN53)**, **DeepInfra**, and **AkashML**, plus offline EVM wallet creation/import, Strict Offline Mode funding/bridge/swap parity, Gateway overdraft checks, CCTP fee floors, and 12-pair Cross-Rail Bridging.
- **Native Secrets & SSH Broker (`nearai/op-broker`, MIT) & Windows AppContainer Sandbox (`cloak-win-sandbox`)** — Cross-OS biometric broker across macOS (Touch ID/Login Password), Windows (Named Pipes + Windows Hello), and Linux (`SO_PEERCRED` Unix sockets + Polkit/PAM) for 1Password secrets (`op-remote`), Git commit signing (`git-ssh-sign`), OpenSSH 8.9+ hostbound timed SSH approvals, and hardened reverse SSH tunnels to cloud VMs — plus shared Windows AppContainer confinement (`core/crates/cloak-win-sandbox`, per-worker SIDs, WFP network scoping, handle-pinned non-reparse Modify-only ACLs, pre-resume kernel token verification, and kill-on-close Job Objects across Privacy Pools v2, Orbio Incognito, Offline Media, and `cloak-share-worker`).
- **Cloak Private Funds *(beta / dev-gated components)*** — Unified **EVM Shielded** and **Zcash (ZEC, Testnet Beta)** private wallet with `SM-1`–`SM-7` anti-footgun guardrails. Privacy Pools v2 (Base, Ethereum, Sepolia) ships behind a local Beta Terms gate + on-demand Apple-notarized `anon_funds_ppv2` Runtime Pack with an interactive Pool Explorer, live privacy advisor, incremental `.state2` checkpoints, bulk-only ASP firewall over fresh per-tx rotating Tor circuits, hardened CCIP-Read SSRF/64 KiB-capped Base/L2 Tor ENS `.eth` resolution (including RAILGUN ENS over Tor), inbound note discovery, unified ETH recovery, strict Chainlink oracle checks (`1h` `ETH/USD`, `24h` `USDC/USD`, zero synthetic `$1.00` fallback), and Windows/Linux RAILGUN mainnet-lock & owner-auth `exportViewingKey` parity. **Zcash Private Funds** ([guide](docs/zcash-wallet.md)) adds an isolated 24-word ZIP-32 shielded-only wallet (`utest1…` Unified Addresses, SQLCipher DB encryption, Tor-first `lightwalletd`/`Zaino` routing, durable pre-broadcast journal + `outcomeUnknown` reconciliation, and inert plain-text memos via on-demand `anon_funds_zcash`; Mainnet compile-time locked until Phase 4 audit). **Private previews (mainnet compile-locked off pending audit):** **Zama Confidential Tokens** (Sepolia preview, `Private → Zama`), **Tacit & STARFISH 10x** (cross-OS), **SEAL** (Sepolia), **PQAI Ethereum** (`hegota-devnet-0`), **Aztec & `zk.money`** (Revolut zkTLS desktop-mobile handoff; `AztecWalletView` dev-gated on Windows/Linux), **Monerium** (SEPA Instant ↔ EURe, sandbox default), and **Gnosis VPN** (HOPR mixnet). Funded Sepolia and Base checks, physical Ledger and Trezor checks, and an independent third-party audit are still pending.
- **Work & Scientific Workbenches *(platform scope tracked per OS in `reference/capability-manifest.v1.json`)*** — **Taskmarket** (macOS, Windows, Linux: finding, isolated-chat drafting, and requesting USDC agent tasks), **Yukon Research Workbench** (macOS, Windows, Linux: cross-platform read-only challenge explorer, lossless frontier/Pareto charts, offline Privacy Shield preflight, and 4 Local Context `cloak_yukon_*` MCP tools with strict home-confined `O_NOFOLLOW` checkout guards), **POIDH** (macOS + shared Rust M2: on-chain v3 bounty verification, local proof preflight, `pendingWithdrawals`, external-link confirmation, and 4 read-only `cloak_poidh_*` MCP tools), **Arkhai SCM** (macOS Alkahest escrow cockpit + 5 MCP tools; Windows/Linux local quote planner), **Darkbloom Earn** (macOS 27+ idle Apple Silicon serving), **Antseed** (macOS Colony/Network + Stage 5 Personal Agent Home integration; Windows/Linux Network comparison), **Malibu** (macOS Apple Silicon MLX host workbench built on shared `WorkHostPrimitives`), **Pearl v2** (macOS prepaid USD inference workspace), **Bio & Molecule v2** (macOS literature-only Bio Protocol, honest non-ZK Molecule Labs data rooms, 3D Metal PDB viewer with multi-MODEL `BioEmu2` RMSD, hardware gauge, IP X-Ray airlock & drop guards, Evidence Workbench, safe file I/O, LCS notebook diffs, `BioEmu2-MLX` + marimo), and **IMD Swarm** (macOS public worker/job/goal explorer + `cloak_imd_*` MCP tools & offline cache).
- **Connected Apps (Cloak Incognito), Personal Agent Home, `165` Live MCP Tools & Consolidation Roadmap** — Localhost (`127.0.0.1:8742`) gateway with **Personal Agent Home** (`PolicyEpoch` authority kernel, live `PolicyDimensions` sync, owner-only `0600` SHA-256 staged handoff drafts, Proposals Inbox in `Connected Apps → Agent Home`, `cloak home` CLI with `--proposal-hash` + `--epoch` guards, SIWA MCP grants & site coupling, and Windows/Linux `agent_home_action` IPC), unified `app_platform` (**`165` live MCP tools** across **`23` domains** in `reference/mcp-authz-matrix.v1.json`, `remoteAllowedByDefault: false`), 1-Click Connect across 14+ tools, **Private Data Mask** + `NewmeanPII` (blocks on error), corrupt-ledger-quarantining **Spend Guardrails** & **Shielded Grant Ledger**, `cloak capabilities --json` + machine-generated `reference/capability-manifest.v1.json` / `reference/contracts-manifest.v1.json` (distinguishing `enforced` live memory/offline gates from `implemented` consolidation contracts such as `ApprovalBindingV3`, RFC 8785 JCS authoritative policy hashing, `MemoryGovernor` 5-tier work leases, `ObservationReceiptV2`, property-matched `route_eligibility.rs` failover, and `pin_updates.rs` TUF metadata validation), 10-pane Rex-style Settings, Regents Crown geometry, 6-sector Apps Radial Command Wheel, Quick Bar (`⌥Space`), and direct redacted Sentinel feedback with acknowledgement notifications.
- **Formal Verification & Trust Proofs (`formal/`)** — **50 Everystate TLA+ state-machine models (233 configs)** with safety invariants, temporal liveness, and planted-bug checks, **6 decisive OpenShell Z3 containment checks** (`0` undecided), and **21 Lean 4 `CloakPPv2` theorems** (`0` `sorryAx`), surfaced in **Settings → Status & Proofs** and `cloak trust status` / `cloak trust verify`.

## Connected Apps (Cloak Incognito) & Claude Code Quickstart

> Full step-by-step setup guide (1-Click Connect, key rotation/revocation, `ANTHROPIC_API_KEY` vs `ANTHROPIC_AUTH_TOKEN`, Claude model alias mapping, `curl` & Firewall tests, and `cloak` CLI): **[regents.sh/docs/cloak/claude-code](https://regents.sh/docs/cloak/claude-code)**.

1. Keep `Cloak.app` running in your menu bar and open **Settings → Connected Apps**.
2. Click **Connect** next to **Claude Code** (or **Connect App… → Create Key** for a one-time `cloak-<64 hex>` key).
3. Click **Rules…** next to an app to pick its route under **Run with**, its **Model override**, or its **Spending Limits**. **Backup provider** never moves an app off **Local**.

**Desktop inference preview (unreleased).** Mac Chat displays text as an external local server sends it. A server that returns a single answer still works. If a stream breaks, check the server and try again. Cloak does not resend the prompt automatically. Connected Apps on Mac still waits for a complete reply before translating it.

In **Local Models**, reselect a previously guessed TensorFold entry after discovery. Cloak shows **Local server** when it cannot identify the software on port 8080. An engine name describes what the server reports. Another app on the same computer can still forward data elsewhere.

For connected apps, Cloak checks the whole group of tool calls before passing it along. On an interrupted tool reply, check the client’s history before retrying. On Windows and Linux, Hermes may reuse a running Basalt CUDA slot for the same local chat. Its temporary identifier changes at five-minute boundaries and when Cloak restarts. This preview does not install an engine or change the default model.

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

**Cloak Incognito endpoints & bounds:** max request body **`8 MiB`** (`HTTP 413`), max **`4,096` messages**, buffered SSE streaming (`stream: true`), `GET /v1/models`, `POST /v1/messages`, `POST /v1/messages/count_tokens`, `POST /v1/chat/completions`, `POST /v1/responses`, `POST /v1/embeddings`, `POST /v1/decisions`, `POST /v1/systemone`, and authenticated Local Context API (`/v1/context/*` & `/v1/context/mcp`).

> **Privacy boundary:** the **Firewall** (`PrivacyShield` in shared Rust `cloak-core`/`cloak-ffi`) runs pre-send secret blocking + reversible alias masking + opt-in on-device `NewmeanPII` neural PII (**Smart masking**, 12.1 MB, SHA-256 verified; skipped on **Local**; blocks with `503 neural_pii_unavailable` by default on cloud routes unless **Use basic checks** is selected, which tags responses `X-Cloak-Privacy-Mode: degraded-regex-only`). Local prompt rewriting paraphrases `role == "user"` prose on Tor cloud rails and is skipped on **Local** and **NEAR AI**. **Local Access** stays strictly in Local chat unless explicitly granted via the Personal Permission Center.

## LM Studio Add-on

The unreleased [LM Studio add-on](lmstudio-plugin/README.md) routes text chats through Cloak Incognito on the same computer. Replies arrive in one piece. The add-on has been checked with local stand-ins. Use inside LM Studio remains unverified.

## Desktop release notes

[Mac 0.10.9 Beta](CHANGELOG.md#v0109-beta--2026-12-12) introduced separate update feeds. [Check your channel](docs/release.md#updating-cloak-on-macos) before the next preview. Windows and Linux follow separately.

### Work

On Mac builds 878, 919, and 0.11.0 Beta (985/1115/1188), open **Work** in **All modes**. Taskmarket starts disabled on a fresh installation. Check the status above **Earn** before searching. Windows (`windows-0.11.0-beta.1`) and Linux (`linux-0.11.0-beta.1`) ship **Work → Taskmarket** and **Arkhai SCM**, with **Work → Yukon** shipped on Mac `0.11.0 Beta (1188)` and implemented on `main` for the next Windows/Linux prerelease cut.

- **Taskmarket → Earn** starts on **All**, including bounties. Find **Highlighted Tasks** above Live Tasks. To open a brief, paste `taskmarket.dev/tasks/<id>` into **Search** and press Return. You can include `https://`. Keep the site name and full task ID. Switch to the task’s network before working on it. Only eligible, open Claim tasks can be claimed.
- **[Arkhai SCM](INTEGRATIONS.md#arkhai-scm)** compares up to three quotes you enter (4,096 bytes total) for a fixed-term GPU rental. Use the price for the whole VM per hour, total fees and a UTC expiry. My deals keeps a local review. Sell estimates gross revenue. Agents & activity prepares an unsent Local Chat brief. Review any existing text in Chat before sending. Cloak makes no reservation, listing or payment.
- **[Yukon](docs/yukon.md) *(0.11.0 Beta, macOS/Windows/Linux on `origin/beta`)*** adds a cross-platform **Work → Yukon** section (**Challenges**, **Runs**, **Submissions**, **Settings**) for read-only public challenge discovery, arbitrary-precision scalar leaderboards, offline pinned receipts with last-seen provenance, home-confined `O_NOFOLLOW` `labinius.fast` checkout SHA-256 inspection, 4 Local Context `cloak_yukon_*` MCP tools, and unsent Local Chat planning briefs. Cloak never invokes the `yukon` CLI, keeps trace capture / CLI telemetry / actual solver model explicitly labeled **Unknown**, and leaves managed runs and submission unavailable.

**Mac beta 878 can show a missing task as eligible.** If you use the CLI or MCP, inspect the task before creating a workspace. With Taskmarket enabled, run `cloak taskmarket inspect --task-id <id>` using the full ID from the task page. A folder name can omit the last characters. If you installed the disk image in Applications, the bundled command is `/Applications/Cloak.app/Contents/MacOS/cloak`. Stop if `task.id` is missing, `unknown` or different, or if `task.chainId` doesn’t match your network. Reopen the full link in **Earn** before retrying.

**Switching local servers with photos.** Mac builds 878 and 919, Windows 0.10.7-beta.1 and Linux 0.10.7-beta.1 can infer image support from a model’s name. When you send a message, Cloak can include photos from earlier turns in the request to the selected local server. If you want to leave earlier photos behind, start a new chat before sending. Confirm image support in the server before attaching new photos.

### Local models on Mac beta 878

In **Import & Pin Local Models (GGUF & MLX)**, take these precautions on build 878.

1. **Save settings before pinning or importing.** Choose **Copy Recipe** on each pin you want to keep. Check the pasted text and save each recipe in a separate private file. If a copy fails, stop. Recipes exclude model files and cannot recover settings already lost.
2. **Avoid overwriting a profile.** Importing a local model saves it immediately with default settings. Reimporting can reset that model’s profile. Pinning or importing another variant can also replace an existing profile when the internal pin IDs share their first 20 bytes. Both pins can still appear.
3. **Check the download before trying again.** If Cloak reports a missing `repo_id`, look in `~/Library/Application Support/Regents Cloak/models/`. Only import a complete copy. For **GGUF**, keep all parts together and choose **Import GGUF…** on a model file. For **Apple Silicon MLX**, choose **Import MLX…** on the folder with `config.json` and all weights. Keep the files in place. A local pin loses the link to the original Hugging Face revision.

**Check which model answered.** Quick Smoke Check and Extended Bench use the first model in Cloak’s discovery list, which can differ from the pin you clicked. With only one model, Run Comparison on Loopback can send both requests to it under different pin names. Try the same non-sensitive prompt directly in each model’s server, one model at a time. Confirm the model ID in the server before relying on results for Connected Apps or Taskmarket.

### Mac 0.10.10 (919)

Build 919 first shipped on Beta. [Check your channel after updating from 774 or 878](docs/release.md#updating-cloak-on-macos).

**Taskmarket.** The CLI checks the full task ID on `inspect` and `workspace`. The `cloak_tm_get_task` tool, highlighted tasks and pasted links also reject a missing or different ID. In the app, check the task ID and network before starting work. If a lookup fails, copy the full ID from the task page before retrying.

**Local models.** Open **Local → Models → Import & Pin Local Models (GGUF & MLX)**. Studio keeps the Hugging Face repository ID and link when you pin a download. New pins with similar IDs keep separate settings. Updating cannot recover an overwritten profile.

- If two pins share a name, check the full ID below the name before you copy, activate or remove one.
- Before changing a pin, choose **Copy Recipe**. Check the pasted text and save it privately. It can include device details and an earlier check result. Keep the model files separately.
- If Cloak says “Couldn’t copy the recipe,” retry **Copy Recipe**. If export fails because the profile is missing, retrying won’t recover it. Pin the same variant from the original source again for default settings, or restore a previously saved recipe.
- **Import GGUF** keeps your settings when Cloak verifies that the pin, its location and all its files are unchanged. If verification is incomplete or the files change, importing again can reset your settings. Keep only the intended vision projector (`mmproj`) in the model folder. With several present, the Mac importer can pick a different one.
- To restore one saved profile, choose **Recipe…**, paste the saved JSON and choose **Import Recipe**. This replaces matching pin details and settings and clears the pin’s installation and verification status. Files stay in place. Importing the GGUF again can reset the restored settings.
- Declining a recommended install keeps your current model. If **Chat** is unavailable, check the message beside the model. Install a missing MLX engine in Local Models. **Local only** blocks engine downloads. If **Unfiltered** needs an adapter, select the model, open **Behavior** and install the adapter or turn off **Unfiltered**.

The **Check which model answered** warning above still applies to build 919, including loopback comparisons.

### Windows and Linux 0.11.0-beta.1

**Check before sending.** A configured server can forward requests even if its address is on this computer. Choose a built-in model to keep inference on this computer. When you continue a conversation, folder search stays off. Closing Review returns to the draft.

Live prereleases are published at [windows-0.11.0-beta.1](https://github.com/regents-ai/cloak/releases/tag/windows-0.11.0-beta.1) (NSIS Setup + MSI with signed in-app updates) and [linux-0.11.0-beta.1](https://github.com/regents-ai/cloak/releases/tag/linux-0.11.0-beta.1) (x64/arm64 DEB/RPM + x64 AppImage). If you are migrating from an earlier preview, see the [0.10.7-beta.1 backup notes](#windows-and-linux-0107-beta1) below.

**Taskmarket.** In **Work → Taskmarket → Earn**, choose **Inspect Brief** on a highlighted task or a search result. You can also paste `taskmarket.dev/tasks/<id>` into search with the full task ID. Check the network, instructions and acceptance checks. If you switch networks, reopen the task. If the brief fails to load, choose **Retry**. If the task or network differs from the card, refresh the list and inspect it again.

Start work from the open brief. **Work in Isolated Chat** opens the instructions and checks in a separate, editable draft. This conversation leaves out your project context, Local notes, profile, memory and device details. If you choose **Try a cloud model**, check the copied text and optional answer. The linked draft keeps the same exclusions even if you switch back to Local. Check the model and server before choosing **Send**. A local server can forward requests. Selecting an agent prepares a command to copy. Check the tool path, especially if you have the same tool in Windows and WSL. If you started from a card on 0.10.7, [back up your work first](#windows-and-linux-0107-beta1).

**Local Chat.** Check the model and the full server address under **Chat destination** before sending a photo. A server on this computer can forward requests. Changing the model or server address leaves earlier images out of the next request. Earlier text, including text extracted from files, can still be included. Start a new chat to leave the conversation behind.

**Retry a message.** If a local server fails to answer a message without attachments, you can switch to an installed built-in model in **Local → Models**. Return to Chat, check the model named above **Ask Again**, then choose **Ask Again**. Your unsent draft stays with its conversation while Cloak is open. The **Local notes** switch keeps its setting across ordinary chats while the app is open. Quitting discards unsent drafts and resets the switch. For a message with a file or photo, return to the original model and server before retrying.

### Windows and Linux 0.10.7-beta.1

Open **Work → Taskmarket → Earn**. If **Set Up Taskmarket** appears, **Skip** closes the tour. Live browsing requires **Cloud allowed** and Tor if configured. Under **Browse Live Tasks**, enter keywords, choose **Browse Tasks**, then **Inspect Brief** on a result. Mac beta 878 also supports **Highlighted Tasks** and opening a task link in search.

**Start work from the open brief.** Choosing a tool directly on a list card can give the agent just the first 220 characters of the description and omit the task’s checks. Use **Copy JSON** on the card to confirm `id` and `chainId`. Choose **Inspect Brief**, then choose Chat or your tool inside the brief.

**If you already started from the list**, pause the agent and back up your edits. Opening the brief alone leaves the files unchanged. Starting work from that brief rewrites `TASK_BRIEF.md` and `CHECKS.json` in the same folder. Verify the full task ID and network before doing this. Discard the old draft or command, check both files against the task and have the agent reread them.

For model settings, open **Local → Models → Import & Pin GGUF Models**.

1. **Back up each pin.** Wait for model checks to finish. A late result can undo changes. Under **Pinned Configurations**, copy a harmless word to the clipboard before choosing **Recipe** for each pin. A failed copy can still show “Copied.” A missing profile can’t be exported. Check the pasted model and settings, save each recipe privately and keep the model files. Stop if you can’t verify a fresh copy.
2. **Watch for resets.** Importing a local GGUF saves default settings immediately. Reimporting or pinning a variant can replace another pin’s settings. If two models’ saved recipes have the same `profile.profileId`, importing either can overwrite the other profile. Keep both backups and avoid restoring them on this version.
3. **Restore from a backup.** For a nonconflicting profile, choose **Import Recipe**, paste the JSON and select **Pin Side-by-Side**. This replaces matching settings and clears the pin’s installation and verification status. Files stay on disk. Importing the GGUF again can reset the restored settings.

**Check which model answered.** Quick Smoke Check and Extended Bench use the first model on the server Cloak picks, which can differ from the pin you clicked. **Compare** sends both requests to that same model. Check the model ID on each server and try the same non-sensitive prompt directly on each one.

### Mac providers

These additional Work providers are available on Mac builds 878 and 919. Public reads require **All modes**.

- **[Antseed](INTEGRATIONS.md#antseed)** lets you browse Network without installing the Antseed command-line tool. Pin up to three offers and compare prices for the same workload. Switch Work providers and return to your comparison. When you return to **Use**, Cloak rechecks the selected route. **Cancel** stops waiting for a reply. A sent request may still incur charges. Colony requires a separate pool worker and a pool you choose. **Get Report** signs a separate request for pool estimates.
- **[POIDH](INTEGRATIONS.md#poidh)** lets you pin a proof bounty and compare it with another across Ethereum, Base and Arbitrum. If Chat is closed, open it and return to your review. Choose **Open unsent brief in Chat** to prepare a checklist request. Cloak submits no proof.
- **[IMD](INTEGRATIONS.md#imd)** shows public workers, jobs and goals. Refresh to see changes or check the time of the last known result. Draft in Chat prepares a status review without starting a job.

### Mac Power Tools and runtime packs

- In **Power Tools… → Routines**, enter a title, schedule and prompt, then choose **Save**. For a daily plan at 8 AM, enter `0 8 * * *`. Choose **Preview** to see the network mode and redactions. Routines don’t run automatically.
- If the list won’t open, restore a readable copy and choose **Reload routines**. Your draft stays in place. In **LoRA Train**, choose **Stop** in the window that started the run and wait for it to finish before starting another.
- In **Settings → General → Runtime Pack Updates**, use **Cancel** during download or verification. If installation fails, read the message before selecting **Retry**. If Cloak names a backup folder, keep it until the pack is working again.

### Desktop changes

These notes cover Mac 0.10.10 and upcoming Windows and Linux updates. For the versions available today, see [GitHub Releases](https://github.com/regents-ai/cloak/releases).

- **OpenFace** shows the exact revision and files before downloading on all three platforms. HTTPS is the default. Optional peer transfers require the sharing helper on Mac and Linux. On Mac, check the name and full bundle ID before confirming an upload. Linux sharing requires Landlock ABI 4 or later. Windows uses HTTPS. See [model sharing requirements](INTEGRATIONS.md#openface-modeltorrent--librqbit-unified-model-sharing).
- **Local Models** keeps the saved list available if Refresh List fails. Check Updates groups publisher changes by model. If a publisher omits file hashes, Cloak says the check is incomplete. On Mac, Verify checks your files against the version in Cloak. Repair keeps your installed copy until every replacement file passes. You can cancel or retry a failed repair.
- **Mac Local Access** opens Library for folder search. If you type while Memory loads or restore a checkpoint with unsaved edits, review your draft before choosing Save Memory. Time Machine can back up these files.
- **Phala** accepts your own key. On Mac 0.10.10, open **Cloud → Phala** in All modes. **Check** verifies the gateway and its public code. It cannot verify the model. Cloak checks the gateway proof and signed reply receipt. A failed receipt check hides the reply even if the provider has already charged for it. Paid exchanges remain unverified. [Phala integration](INTEGRATIONS.md#phala-private-ai-gateway)
- **Updates** on Windows show your saved check preference. On Linux, Settings and the tray point to manual update instructions. On Mac, changing channels clears the previous result and checks the new channel. If a restart is queued, keep Cloak open until the channel change finishes.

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

- **Claude Code & Cloak Incognito Quickstart:** [regents.sh/docs/cloak/claude-code](https://regents.sh/docs/cloak/claude-code)
- **Privacy Pools v2 Guide:** [regents.sh/cloak/guides](https://regents.sh/cloak/guides)
- **Pricing & Payment Methods:** [regents.sh/pricing](https://regents.sh/pricing)
- **Wallet security & recovery (30-day zkAPI limit):** [docs/wallet-security.md](docs/wallet-security.md) · [regents.sh/docs/cloak/wallets](https://regents.sh/docs/cloak/wallets)
- **Zcash Private Funds Wallet (Testnet Beta):** [docs/zcash-wallet.md](docs/zcash-wallet.md) · [Testnet QA Guide](docs/zcash-testnet-qa.md)
- **Architecture & codebase map:** [docs/tech-stack.md](docs/tech-stack.md) · **Formal proofs:** [formal/README.md](formal/README.md) · **Windows/Linux parity:** [docs/windows-plan.md](docs/windows-plan.md) · **Integrations:** [INTEGRATIONS.md](INTEGRATIONS.md) · **Runbook:** [docs/dev-runbook.md](docs/dev-runbook.md) · **Licenses:** [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)
- **Issues & feedback:** [GitHub Issues](https://github.com/regents-ai/cloak/issues) · [Patchbay](https://regents.sh/patchbay/cloak) · [@regents_sh](https://x.com/regents_sh) · [build@regents.sh](mailto:build@regents.sh)
