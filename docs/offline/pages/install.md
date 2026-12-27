# Install & first-time setup

Download, verify SHA-256 checksums & signatures, and complete first-run setup on macOS (DMG/Homebrew/Sparkle), Windows, Linux, iOS TestFlight, and Android, plus Cloak Dev A–Z.

## Update this installation

Open [Settings → General](cloak://settings/general), review **Update Channel**, then choose **Check Now**.
If automatic updates are unavailable for your platform, use the [download page](https://regents.sh/cloak/download).

## Install on another computer

1. Choose the installer for the operating system and processor on the [download page](https://regents.sh/cloak/download).
2. Get the checksum file from that same release. Compare the installer filename and SHA-256 digest with its entry.
3. If they differ, discard the installer and download it again. Check the publisher before opening a signed installer.

### macOS

On a Mac, run `shasum -a 256` followed by a space and drag the downloaded disk image into Terminal to insert its path.
Press Return. After verifying the checksum, open the disk image and drag Cloak to Applications.

### Windows

In PowerShell, run `Get-FileHash -Algorithm SHA256` followed by the path to the downloaded installer.
After checking the result, open the installer and follow the setup steps.

### Linux

Run `sha256sum` followed by the path to the downloaded file.
After verifying it, open the package with your distribution’s installer or mark the AppImage executable and launch it.

### Release history

[Earlier installers and checksums](https://github.com/regents-ai/cloak/releases) are grouped by release.
Use the checksum from the release you downloaded.

## Mobile Companions: iOS TestFlight & Android

On [Regents Mobile](/mobile#ios-testflight-invite), you can keep larger text turned on. Below the download buttons, choose **APK SHA-256** to find the checksum. For the next TestFlight wave, enter your Apple ID email and choose **Request Invite**.

### iPhone & iPad (`iOS 18+` — Public TestFlight Beta)

TestFlight shows which build you can install. Check the [iPhone guide](/docs/iphone) before downloading a model. Offline Inkling 2 Mini chat requires at least **8 GB RAM** and **13 GB of free storage**. Cloud chat and desktop pairing are available on compatible iPhones without downloading a model.

1. Install Apple's [TestFlight app](https://apps.apple.com/app/testflight/id899247664).
2. Open the invite on your iPhone from [regents.sh/mobile](/mobile) and tap **Accept → Install**.
3. Pair with your desktop Cloak app via **Chat → Phone Companion** or **Settings → Remote Hosts → Use on iOS & Android**.

### Android (`Android 11+ ARM64` — Open APK Beta)

1. Download `regents-android-v3.0.0-beta.9-arm64.apk` from [Regents Mobile](/mobile). This beta is a direct download. Public Google Play availability is unconfirmed.
2. Check the APK’s SHA-256 against `cf1a6dfb62e2e8311a6d03d9f2edbc40faecb9c9392e43d4b29fb0e5f4823e3b` in the [beta 9 release notes](https://github.com/regents-ai/android/releases/tag/v3.0.0-beta.9). If it differs, discard the file and download it again. See the [Android install guide](/cloak/guides/install-android) for verification commands and updates.
3. For a phone with 4–6 GB of RAM, start with Qwen 2.5 1.5B. On phones with 8 GB or more, try Gemma 4 E2B. Check available memory in the app before loading a model.

## First-Time Tour & Initial Setup Checklist

When you launch Cloak for the first time, the **Welcome Tour** (`⌘/` to reopen anytime) walks you through four choices that set up every downstream pillar:

1. **Review the combined offline Beta Terms (Optional for Wallets):** Accepting the offline Beta Terms once unlocks optional Private Cloud wallet creation (`Venice`, `Boundless`, `Surplus`, `OpenGradient $OPG`, `zkAPI`) and **Private Funds** without requiring you to deposit money first.
2. **Choose your starting Security Profile (`Connections`):** Pick **`Local only`** (zero internet for models/wallets), **`Anon only`** (*macOS-only today:* `Local` + `zkAPI` over Tor + cover traffic + prompt rewriter), or **`All modes`** (default — unlocks cross-OS cloud providers, Private Funds, Taskmarket, and signed auto-updates).
3. **Pick a Local Everyday Model (Optional):** Let Cloak match a model to your exact RAM/VRAM in [Models & Studio](/docs/cloak/local/models) — for example **Qwen 3.5 4B** on 8 GB Macs, **Inkling 2 Mini Fast MLX** on 16–24 GB Macs, **Qwen4-35B-A3B** MoE on 32 GB+ Macs, or **Qwen 3.5 9B / Inkling Ora** on Windows/Linux GPUs — or attach an existing **Ollama** or **LM Studio** server at `$0`.
4. **Optionally connect your coding agents & phone:** Open [Connected Apps & Cloak Incognito](/docs/cloak/apps) for 1-click wiring to Claude Code, Codex, OpenCode, or Hermes 1.0, and check [Quick Controls](/docs/cloak/quick-controls) to bind your global **Quick Bar** and **Radial Command Wheel** shortcuts.

## How Install Ties All Five Pillars Together

Installation creates the single local root that every Cloak subsystem shares: device-only encrypted storage (`0o700` owner-only folders excluded from Spotlight & Time Machine on macOS, DPAPI on Windows, Secret Service / `0o700` dirs on Linux), the Cloak Incognito local listener (`127.0.0.1:8742`), the offline OS speech & neural PII runtimes, and the isolated keychains separating chat keys, NEAR keys, EVM cloud wallets, Zcash seeds, and Privacy Pools notes. Updating or deleting `Cloak.app` never touches your local models, chats, or wallets—only explicitly resetting `Application Support` or OS keychain items removes local custody.

## Use Cases

### Use Case 1: Five-Minute Zero-Account Local Laptop Setup
Install via `brew install --cask regents-ai/tap/regents-cloak`, switch **Connections** to **`Local only`**, and download `Inkling 2 Mini` in **Local → Models**. Disconnect from Wi-Fi on a flight: local chat, voice dictation, and folder RAG work completely offline with zero telemetry.

### Use Case 2: Reproducible Security-Verified Workstation Rollout
On an engineering workstation, download the pinned macOS DMG or Linux `.deb` alongside its `SHA256SUMS.txt`, verify both digests and Apple Developer ID `Team 367G3Z7G3J` (or Linux `bwrap` + Landlock probe in **Settings → Status & Proofs**), symlink `/usr/local/bin/cloak`, and run `cloak verify && cloak crypto-status --json` in an onboarding script.

### Use Case 3: Multi-Device Desktop + iPhone Approval Loop
Install Cloak on your Mac Studio (or Windows GPU desktop) for heavy local `Qwen4-35B-A3B` inference, install **Regents Mobile** via TestFlight on your iPhone, and pair them under **Settings → Remote Hosts → Use on iOS & Android**. You can stream answers from your home desktop over E2EE LAN/Tailscale and sign high-value Taskmarket or Private Funds approvals with Face ID on the go.

## Try combining with…

- [Menu Bar, Quick Bar & Radial Command Wheel](/docs/cloak/quick-controls) — set global hotkeys immediately after install.
- [Models & Studio](/docs/cloak/local/models) — download hardware-matched local LLMs or point Cloak at Ollama / LM Studio.
- [Complete Settings Reference](/docs/cloak/settings) — tour all 10 Rex-style Settings panes and customize themes, ports, and notifications.
- [Wallet Security, Encrypted Backups & Recovery](/docs/cloak/wallets) — back up newly generated keys to an encrypted `.cloakvault` file right after setup.

<details class="docs-agent-details">
<summary>More Details</summary>

**Written for agents:**

- **Canonical download & verification endpoints:**
  - Web hub & checksums: `https://regents.sh/cloak/download`, `https://regents.sh/cloak/install`, `https://regents.sh/cloak/download/mac`.
  - Release feed: `https://github.com/regents-ai/cloak/releases/download/<tag>/SHA256SUMS.txt` + `checksums.json` (never floating "latest" mutable download URLs).
  - macOS Signing Team ID: `367G3Z7G3J` (Developer ID Application + Apple Notarization + Sparkle 2.8.1 EdDSA, plus `ML-DSA-65` FIPS 204 verification in `cloak verify-release` / `Updates.swift` once `pq_release_public_key` is enrolled).
- **Storage & runtime locations (macOS):**
  - App bundle: `/Applications/Cloak.app` (dev builds: `/Applications/Cloak Dev <Letter>.app`, bundle ID `sh.regents.cloak.dev.<letter>`).
  - CLI symlink target: `/Applications/Cloak.app/Contents/MacOS/cloak`.
  - App data dir: `~/Library/Application Support/Regents Cloak/` (`0o700`, excluded from Spotlight/Time Machine where supported; contains `models/`, `pay/disk.img`, `wallet/`, `taskmarket/`, `rag/`, `control/boot/`).
  - On-demand runtime packs: `vmlx` (Apple MLX), `linux_vm` (`2048 MiB` demand-paged boot / `512 MiB` idle virtio-balloon Sealed Linux MicroVM), `anon_funds_ppv2` (`~91 MB` Apple-notarized `@0xbow/privacy-pools-v2-sdk@1.1.0` worker, `PROD_EXCLUSION_OK`), `orbio_incognito` (Apple-notarized sandboxed zero-network Orbio Incognito E2EE worker), and optional `anon_funds_zcash` (Zcash Testnet Beta).
- **Windows / Linux differences:**
  - Windows (`Tauri v2`, Windows 11 `x86_64`): `.exe` (NSIS) / `.msi`, WebView2, DPAPI secret storage, Windows Hello, `cloak-win-sandbox` AppContainer, `tauri-plugin-updater`. (`zkAPI`, `Darkbloom`, and `Malibu Host` are macOS-only.)
  - Linux (`Tauri v2`, Ubuntu 24.04 LTS / Fedora 41+ `x86_64` kernel `>= 6.7` + `ARM64` `.deb`/`.rpm`): `.deb`, `.rpm`, and `x64` `.AppImage`, `bubblewrap` (`--unshare-net`) + Landlock ABI v4 worker sandbox, Freedesktop Secret Service (`oo7`), Polkit. (`zkAPI`, `Darkbloom`, and `Malibu Host` are macOS-only.)
- See the [download page](/cloak/download) for current platform versions. The public Mac release uses Apple Developer ID, notarization and Sparkle. The optional ML-DSA-65 checksum signature is inactive.

</details>
