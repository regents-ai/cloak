<p>
  <img src="docs/media/cloak-crown.gif" width="120" height="120" alt="Regents Cloak" />
</p>

# Regents Cloak

[![Latest Release](https://img.shields.io/github/v/release/regents-ai/cloak?label=release)](https://github.com/regents-ai/cloak/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Cloak is an open-source desktop app for working with AI on your own computer. Ask about a document offline, send a selected passage to a cloud model or prepare work for someone else to review.

[Download Cloak](https://regents.sh/cloak/download) · [Getting started](https://regents.sh/docs/cloak) · [Connect Claude Code](https://regents.sh/docs/cloak/claude-code) · [Releases](https://github.com/regents-ai/cloak/releases) · [Changelog](CHANGELOG.md)

> **Mac Beta · 0.12.0-beta.8 (2729)** On betas 3 through 7 with the default profile, choose **Cloak → Check for Updates → Download → Install and Restart**.
> Using a separate profile on beta 7? Quit Cloak, install the disk image and reopen your chosen profile explicitly. The restart fix applies to updates that start on beta 8.
> For offline transcription, download **TinyASR** in **Local → Voice → Speech to Text**. [Voice guide](docs/quill.md#choose-speech-recognition)
> On beta 1 or 2, choose **Settings → Updates → Beta → Check Now → Download & Verify**.
> Open the verified installer, quit Cloak, replace Cloak in Applications and reopen it.
> On 0.11.x, choose the **Beta** update channel, then **Check for Updates**. Keep a backup of your data until you review the upgrade.
> Use **Local → Offline Packs → Backup & Restore** to import chats. Keep your 0.11.x data until you have checked the import.
> Open [Quill](docs/quill.md) to chat, review requests or try a forecast with fictional markets.
> [Desktop guide](desktop/README.md) · [Mac beta notes](desktop/release-notes.md) · [Team handoffs](docs/quill.md#follow-a-handoff)

| Download | System | Microphone |
| --- | --- | --- |
| [Mac beta][mac-beta] · 0.12.0 | Apple silicon, macOS 15+ · GPUI | Live voice on macOS 26 or later, dictation where supported |
| [Mac stable][mac-stable] · 0.11.12 (1772) | Apple silicon, macOS 26+ · SwiftUI | Chat, Quick Prompt and Voice Notes with Apple Speech |
| [Windows][win-setup] · 0.11.5 | Windows 11 x64 · Tauri | Requires a local Windows Speech recognizer |
| [AppImage][linux-appimage], [DEB][linux-deb], [RPM][linux-rpm] · 0.11.5 beta | Linux x86-64 · Tauri | Type or paste |
| [DEB][arm-deb], [RPM][arm-rpm] · 0.11.5 beta | Linux ARM64 · Tauri | Type or paste |

**Talk to Quill on macOS 26 or later.** Starting with Mac beta 4 build 2682, open **Local → Voice** with a local model
running. Click the microphone once, then pause for each spoken answer. You can interrupt or ask a follow-up.
The microphone stays on when you switch apps. Click the wave in the Mac menu bar to stop listening.
If the transcript shows only a dot, stop listening and type in **Quill → Chat**.

Live voice needs microphone permission and an installed speech language. To dictate a draft you can review,
hold **Control+Shift+Space** and release it when you finish speaking. Choose **Send** when ready.
Earlier versions of macOS support on-device dictation where available.

[Upgrade to the Mac beta][upgrade-mac] · [Desktop guide](desktop/README.md) · [Quill](docs/quill.md)

[upgrade-mac]: CHANGELOG.md#v0120-beta4-macos-beta--2026-12-26
[mac-beta]: https://regents.sh/docs/cloak/install#mac-beta
[mac-stable]: https://github.com/regents-ai/cloak/releases/download/0.11.12-1772/Regents-Cloak-0.11.12-1772.dmg
[win-setup]: https://github.com/regents-ai/cloak/releases/download/windows-0.11.5/Regents.Cloak_0.11.5_x64-setup.exe
[linux-appimage]: https://github.com/regents-ai/cloak/releases/download/linux-0.11.5/Regents.Cloak_0.11.5_amd64.AppImage
[linux-deb]: https://github.com/regents-ai/cloak/releases/download/linux-0.11.5/Regents.Cloak_0.11.5_amd64.deb
[linux-rpm]: https://github.com/regents-ai/cloak/releases/download/linux-0.11.5/Regents.Cloak-0.11.5-1.x86_64.rpm
[arm-deb]: https://github.com/regents-ai/cloak/releases/download/linux-0.11.5/Regents.Cloak_0.11.5_arm64.deb
[arm-rpm]: https://github.com/regents-ai/cloak/releases/download/linux-0.11.5/Regents.Cloak-0.11.5-1.aarch64.rpm

## Try it with one document

Install a [local model](https://regents.sh/docs/cloak/local/models) and its runtime while connected. Choose a model that fits your memory and disk space. Once both are ready, local chat works offline without a Cloak account, subscription or wallet.

Start a local chat and paste a sample clause.

> This agreement renews annually unless either party gives at least 30 days’ written notice before the renewal date.

Ask **“How much notice is required? Quote the passage and tell me what’s missing.”** Check that the answer includes written notice, the 30-day minimum and the missing renewal date. For your own documents, [approve a folder](https://regents.sh/docs/cloak/local/access) and check the passage against the latest file.

![Cloak desktop workspace](docs/media/cloak-hero.jpg)

## Four modes

| Mode | What to try |
| --- | --- |
| [Local AI](https://regents.sh/docs/cloak/local/projects) | Work with your own files. Select a project and check which sources the model used. |
| [Private Cloud AI](https://regents.sh/docs/cloak/cloud) | Get a second opinion in a fresh chat. Share only the excerpt you need. Check who can read it, retention terms and price. |
| P2P, Onchain and AI Apps | [Connect a coding tool](https://regents.sh/docs/cloak/apps), [compare compute offers](https://regents.sh/docs/cloak/work/antseed) or [inspect a job](https://regents.sh/docs/cloak/work/taskmarket). Count retries, fees and review time before committing. |
| [Desktop Wallet](https://regents.sh/docs/cloak/wallets) | Review the network, recipient, amount and fees. If the result is unclear, check the original transaction before retrying. |

**Before funding a wallet**, read the [Private Funds guide](https://regents.sh/docs/cloak/private). On Mac, `.cloakvault` backs up supported operating wallets. The shielded EVM wallet requires its separate 12-word phrase. Zcash uses 24 words and a birthday height. Keep recovery material offline. Cloak has not completed an independent security audit.

## Install

[Choose your installer](https://regents.sh/cloak/download) and check its version and system requirements above.

### Mac

In the GPUI beta, open **Settings → Updates**. On 0.11.12, use **Cloak → Check for Updates** and choose the channel in **Settings → General**. Optional Darkbloom Earn on the SwiftUI app requires macOS 27+.

**Homebrew** installs the stable app and adds the `cloak` command to your path.

```sh
brew install --cask regents-ai/tap/regents-cloak
```

**Manual or offline installation.** Download the disk image and `SHA256SUMS.txt` from the same [Mac release](https://github.com/regents-ai/cloak/releases). Transfer both if needed. Verify the image before opening it, quit Cloak, then copy the app to Applications.

**Five SHA-256-pinned on-demand runtime packs** (4 core + Apple-notarized **Zcash Testnet Beta**) download only when needed — with full clickable GitHub source URLs shown inline — and are verified against Cloak's Apple-notarized `manifest.json` (with automatic stale-pin `"Update required"` detection in Settings):

| Runtime Pack | Archive | Size | Role |
| --- | --- | :---: | --- |
| **Apple Silicon MLX Engine (`vmlx`)** | `Cloak-Runtime-vmlx-*.tar.gz` | ~22 MB | Apple-notarized pure-Swift MLX + vision worker (`cloak-worker-vmlx`) |
| **Sealed Linux MicroVM (`linux_vm`)** | `Cloak-Runtime-linux-vm-*.tar.gz` | ~134 MB | Ephemeral NIC-less arm64 Linux kernel + initramfs for Tor-routed zkAPI, Private Cloud over Tor, and Sealed Agent Box |
| **Privacy Pools v2 Runtime (`anon_funds_ppv2`)** | `Cloak-Runtime-anon-funds-ppv2-*.tar.gz` | ~91 MB | Apple-notarized standalone arm64 `node` + `@0xbow/privacy-pools-v2-sdk` worker for Cloak Private Funds (never bundled inside `Cloak.app`; `PROD_EXCLUSION_OK` enforced) |
| **Zcash Shielded Wallet Runtime (`anon_funds_zcash`)** | `Cloak-Runtime-anon-funds-zcash-*.tar.gz` | ~6 MB | Apple-notarized standalone arm64 Rust Zcash worker (`cloak-zcash-wallet`, isolated 24-word ZIP-32 custody, SQLCipher + Orchard/Sapling) downloaded inline over Tor for **Zcash Private Funds (Testnet Beta)** (never bundled inside `Cloak.app`) |
| **Orbio Incognito Runtime (`orbio_incognito`)** | `Cloak-Runtime-orbio-incognito-*.tar.gz` | ~44 MB | Apple-notarized sandboxed zero-network worker for attested Orbio Incognito E2EE inference (never bundled inside `Cloak.app`; `PROD_EXCLUSION_OK` enforced) |

Replace the example filename below with the image you downloaded. Compare the hash with the matching entry in `SHA256SUMS.txt`. If it differs, stop. After installation, compare **Fingerprint** and **Apple Signature** in **Settings → Status & Proofs** with the binary hash and CDHash in that release’s `checksums.json`.

```sh
dmg="$HOME/Downloads/Regents-Cloak-VERSION-BUILD.dmg"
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

From the [download page](https://regents.sh/cloak/download), choose Setup or MSI for Windows 11. On Linux, choose the package for your distribution and CPU. Compare its checksum with the file published alongside that installer. See the [platform requirements](https://regents.sh/docs/cloak/install) before installing.

For current per-platform capabilities and status tiers, see [reference/capability-manifest.v1.json](reference/capability-manifest.v1.json) and [GitHub Releases](https://github.com/regents-ai/cloak/releases) (the original `2026-12-07` Phase 1–4 architecture plan is preserved as a historical snapshot in [docs/windows-plan.md](docs/windows-plan.md)).

## Cost & Payment Methods

Local chat runs on your hardware. Cloud providers and networks set their own charges. Budget for the whole job, including retries. A failed or interrupted reply can still be billed. Check [pricing](https://regents.sh/pricing) and the provider’s current terms.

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

<a id="modes"></a>

## Chat routes and local hosting

In the released Mac app, the first turn sets the route for that conversation. The **Guarantees** pill at the bottom of Chat's sidebar sums up the chat's active protections; press it for the full live list.

| Mode | Where inference runs | What leaves your machine | Payment / auth | What can still link requests |
| --- | --- | --- | --- | --- |
| **1. Local** (`⌘1`) | On-device (`vmlx-swift` MLX, `nanoattention` Zig+Metal, Metal/Vulkan/CUDA `llama.cpp` + `libmtmd` vision, or loopback `127.0.0.1` servers) | Nothing during chat once weights download | Free · no account | Nothing leaves your machine |
| **2. NEAR AI** (`⌘2`) | [NEAR AI Cloud](https://cloud.near.ai) (Confidential TEE catalog — Intel TDX + NVIDIA GPU enclaves) | Shielded prompt as written, **E2EE v4** encrypted to the verified enclave + Ed25519 `provider_tee` / `gateway` response signatures + hybrid PQ TLS (`X25519MLKEM768`, optional strict `require_pq` & Tor) | Your NEAR AI Cloud API key | Your NEAR API key identifies your NEAR account |
| **3. Private Cloud** (`⌘3`) | [Venice AI](https://venice.ai), [Boundless](https://boundless.network) + Tempo, or [Surplus Intelligence](https://surplusintelligence.ai) (`@AskSurplus`, `:zdr`) | Shielded, locally rephrased user text over per-conversation Tor circuits (or optional Direct HTTPS for Venice/Surplus); app attribution off by default | Local Base `USDC` (`x402` / Permit2 `upto`), Venice DIEM/USD key, Tempo `USDC.e` (`MPP`), or Surplus key | A reused wallet address, channel, or API key can link chats |
| **4. Anon Inference** (`⌘4`) | [Open Anonymity](https://zkapi.openanonymity.ai) (`zkAPI`) over Tor | Shielded, locally rephrased user text over per-conversation Tor circuits | Fresh one-time ZK key per turn drawn from a reusable ETH deposit — no provider account or linked API key | Prompt content, thread history, and timing can still correlate requests |
| **5. Darkbloom Earn** | On your Mac via [Darkbloom](https://darkbloom.dev) ([EigenLayer](https://eigenlayer.xyz)) | **My apps** stays on your Mac; **Earn** serves idle compute to Darkbloom | Earn payouts on idle Apple Silicon (`0%` platform cut, macOS 27+) | Linked `console.darkbloom.dev` provider account (**Earn** only) |

![Cloak Ecosystem Stack](docs/media/cloak-ecosystem-banner.png)

## Features

For availability by operating system and build, start with the [capability manifest](reference/capability-manifest.v1.json). A provider listed in the [catalog](reference/provider-catalog.v1.json) may require a key, a runtime or a particular platform.

- **Local AI.** [Choose a model](https://regents.sh/docs/cloak/local/models), reuse an existing local server or browse [OpenFace](https://regents.sh/docs/cloak/local/openface-swarm). Compare results on your own workload with [Cloak Benchmarks](https://regents.sh/cloak/benchmarks).
- **Project context.** Use [Local Access](https://regents.sh/docs/cloak/local/access) for approved folders, files and preferences. Review [secrets and SSH permissions](https://regents.sh/docs/cloak/local/secrets-broker) separately.
- **Cloud requests.** Compare [providers](https://regents.sh/docs/cloak/cloud) by content visibility, account linkage, retention and cost. [Masking](https://regents.sh/docs/cloak/firewall) can miss details. Check the outgoing text.
- **Work and research.** Read the acceptance test in a [Taskmarket brief](https://regents.sh/docs/cloak/work/taskmarket), check [bounty evidence](https://regents.sh/docs/cloak/work/poidh) or compare [Yukon trials](https://regents.sh/docs/cloak/work/yukon). Check the submission status separately from the local draft.
- **Wallets.** Consult the [recovery checklist](docs/wallet-security.md) for each wallet. Review the limits of [Privacy Pools](https://regents.sh/docs/cloak/private/privacy-pools-v2), [RAILGUN](https://regents.sh/docs/cloak/private/railgun) and the [Zcash testnet beta](docs/zcash-wallet.md).
- **Evidence.** Review [what receipts establish](https://regents.sh/docs/cloak/trust-and-receipts) and check the result against the original task. The [formal verification suite](formal/README.md) covers 50 TLA+ models across 233 configurations.

## Connected Apps (Cloak Incognito) & Claude Code Quickstart

Cloak checks the requests a tool sends to `http://127.0.0.1:8742`. The tool may also contact other services directly. Start with a harmless prompt, verify its destination in Cloak and review the client’s folder permissions separately.

> Full step-by-step setup guide (1-Click Connect, key rotation/revocation, `ANTHROPIC_API_KEY` vs `ANTHROPIC_AUTH_TOKEN`, Claude model alias mapping, `curl` & Firewall tests, and `cloak` CLI): **[regents.sh/docs/cloak/claude-code](https://regents.sh/docs/cloak/claude-code)**.

1. In **Apps → Apps & Rules**, start Connected Apps. Under **Coding Agents**, choose **Connect** next to **Claude Code**.
2. Choose the route and review its spending limits. For project work, restrict the client to the project folder.
3. Open **Apps → Agent Firewall**. New connections start with **Keep tool results local** on. Existing connections keep
   their settings. If a cloud conversation pauses after a tool runs, continue locally or start a new chat.
   Turn on **Text replies only** for advice without tool calls.
4. Check **Live Activity**. A blocked reply means the model already processed the request and the provider may charge for it.

Cloak checks tool names against each request. An offered tool can still perform a risky action.
Keep the client's own file, command and network restrictions in place.
[See the desktop guide](docs/offline/pages/desktop-workflow.md#agent-firewall).

**Share Nanocode Offline on Apple silicon (unreleased).** Terminal and Cloak can use one running model.
Install [Nanocode](https://github.com/nanocodexyz/nanocode) and its
[offline engine](https://github.com/nanocodexyz/nc-offline-engine#build--install-macos-apple-silicon)
(`nc-offline-server` and `qwen4.metallib`). The first model download is about 33 GB.
The engine can cache prompt prefixes on disk. Keep it on the default loopback address.

1. In Terminal, run `nanocode --model offline` and wait for it to be ready.
2. In Cloak, go to **Local → Models → Engines** and click **Refresh Servers**.
   Under **Nanocode Offline**, choose **Approve Endpoint**, then **Use in Chat**.
3. In **Quill → Chat**, choose **Nanocode Offline** in the model picker. For Agent mode, also choose a project.
   Each conversation has its own Stop button.

If Nanocode changes ports, refresh and approve the new address. If you set `NANOCODE_OFFLINE_DIR`,
launch both apps with the same absolute path. Cloak treats Nanocode as an external local server.
**Offline Session** keeps external servers paused.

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

See the [changelog](CHANGELOG.md) for released builds and current work. [Check your channel](docs/release.md#updating-cloak-on-macos) before the next Mac preview. Windows and Linux ship separately.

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

- **OpenFace** shows the exact revision and files before downloading on all three platforms. HTTPS is the default. Optional peer transfers require the sharing helper on Mac and Linux. On Mac, check the name and full bundle ID before confirming an upload. Linux sharing requires Landlock ABI 4 or later. Windows uses HTTPS. See [model sharing requirements](INTEGRATIONS.md#openface-modeltorrent--librqbit-unified-model-sharing--model-swarm).
- **Local Models** keeps the saved list available if Refresh List fails. Check Updates groups publisher changes by model. If a publisher omits file hashes, Cloak says the check is incomplete. On Mac, Verify checks your files against the version in Cloak. Repair keeps your installed copy until every replacement file passes. You can cancel or retry a failed repair.
- **Mac Local Access** opens Library for folder search. If you type while Memory loads or restore a checkpoint with unsaved edits, review your draft before choosing Save Memory. Time Machine can back up these files.
- **Phala** accepts your own key. On Mac 0.10.10, open **Cloud → Phala** in All modes. **Check** verifies the gateway and its public code. It cannot verify the model. Cloak checks the gateway proof and signed reply receipt. A failed receipt check hides the reply even if the provider has already charged for it. Paid exchanges remain unverified. [Phala integration](INTEGRATIONS.md#phala-private-ai-gateway)
- **Updates** on Windows show your saved check preference. On Linux, Settings and the tray point to manual update instructions. On Mac, changing channels clears the previous result and checks the new channel. If a restart is queued, keep Cloak open until the channel change finishes.

## Build from source

For the **GPUI desktop**, follow the [desktop build instructions](desktop/README.md).

**Legacy macOS app** (Apple silicon, macOS 26+, Xcode / Swift 6.2+, Rust, Go, `uv`, Docker for Linux guest, optional standalone arm64 `node` for Pack 3):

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
