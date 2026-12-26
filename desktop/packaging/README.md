# Cloak GPUI Desktop Packaging (macOS, Linux, Windows)

Cross-platform packaging templates, self-contained assets, and dev build automation for the native GPUI Kit (`desktop/`) shell with strict side-by-side isolation between production (`cloak://`) and dev (`cloak-dev://`) channels.

All canonical icons and OS packaging fragments live under `desktop/packaging/assets/` so `desktop/` is self-contained with zero packaging or runtime path dependencies on legacy Tauri or Xcode bundle directories:

- `desktop/packaging/assets/icons/` — `AppIcon.icns`, `icon.ico`, `icon.png`, `128x128.png`, `128x128@2x.png`, `32x32.png`
- `desktop/packaging/assets/linux/` — `apparmor-regents-cloak`, `sh.regents.cloak.policy`, `deb-postinst.sh`
- `desktop/packaging/assets/windows/` — `path.wxs`, `path.nsh`, `media-appcontainer.ps1`

## Connecting local agents

Standard packages include the `cloak` CLI and MCP bridge. Connected Apps uses the bundled executable for stdio clients.
It lives at `Contents/MacOS/cloak` on macOS, `usr/bin/cloak` inside the Linux AppDir and `binaries\cloak.exe` on Windows.
Run `cloak status --data-dir <profile> --json` for the intended desktop, or `cloak status --json` for the default profile.
An explicit profile takes precedence over `CLOAK_IPC_SOCKET`. If that profile is unavailable the command returns an error.
Installation leaves the system PATH untouched.

## Optional bundled Tor

The dev scripts look for Tor in `CLOAK_TOR_DIR` first. Linux and Windows then search `desktop/packaging/assets/tor` followed by `host/.build/tor`. When staged, the Tor executable is pinned by SHA-256 in `manifest.json` at the following bundle paths.

- macOS — `Contents/Resources/tor/tor`
- Linux — `usr/bin/tor` (set `CLOAK_ALLOW_SYSTEM_TOR=1` to also search `/usr/bin/tor` last)
- Windows — `binaries/tor.exe`

## Optional Zcash testnet wallet

Build the native `cloak-zcash-wallet` on the target OS. The reviewed worker revision is
`fe47da75a5553c507e41b8c0a4d73469ca9d3baf`. It supports Orchard on testnet.
Use `cargo build --locked --release --bin cloak-zcash-wallet` in that checkout.
On Linux x86-64, build against the oldest supported system libraries or use
`--target x86_64-unknown-linux-musl` with a matching C compiler for a standalone executable.
For the latter, use the binary under `target/x86_64-unknown-linux-musl/release/`.
Sign the executable before packaging on platforms that require it.

From the Cloak root, point `WORKER` at the worker checkout and `OUT` at an empty staging directory.
On Windows, use the executable ending in `.exe`.

```sh
python3 desktop/scripts/package_zcash_runtime_pack.py \
  --binary "$WORKER/target/release/cloak-zcash-wallet" \
  --notices "$WORKER/THIRD-PARTY-NOTICES.md" --out-dir "$OUT"
```

The archive contains the worker and its notices. The companion manifest pins both files and the archive.
For local verification, extract it under a disposable profile’s `runtime-packs/` directory.
Keep a separate output directory for each target OS and architecture.
Set `CLOAK_RUNTIME_PACK_FRAGMENTS_DIR` to that directory when building Cloak.
On Windows use `$env:CLOAK_RUNTIME_PACK_FRAGMENTS_DIR = $OUT`. Passing a fragment as
`-RuntimePacksManifest` replaces the default list, including mlx-serve.
On Apple Silicon, also pass `--runtime-packs-manifest desktop/packaging/runtime-packs-macos-arm64.json` to keep the other packs.

For a separately approved release, pass `--release-tag` with the intended GitHub tag to the packaging command.
This records the download URL. The command never uploads files.
Verify the published bytes against the archive digest before distributing an app that offers the download.

## macOS (`arm64`)

Use [`desktop/scripts/build_macos_dev.sh`](../scripts/build_macos_dev.sh) with a mandatory single uppercase letter (`A`–`Z`) to build, sign, verify, and install an isolated `Cloak Dev <Letter>.app` bundle:

```bash
./desktop/scripts/build_macos_dev.sh S
```

- **Bundle identity & scheme isolation:** `CFBundleDisplayName=Cloak Dev <Letter>`, `CFBundleIdentifier=sh.regents.cloak.dev.<letter>`, and `CFBundleURLSchemes=["cloak-dev-<letter>"]` ONLY (reserving `cloak://` exclusively for production `/Applications/Cloak.app`).
- **Data directory isolation:** Automatically resolves to `~/Library/Application Support/Regents Cloak GPUI Dev <Letter>` when launched from a dev `.app` bundle (without touching production `~/Library/Application Support/Regents Cloak`).
- **Staged helpers:** `Contents/Helpers/cloak-agent`, `Contents/Helpers/llama-server` (pinned `llama.cpp b13468` + `.dylib`s), `Contents/Helpers/cloak-share-worker`, `Contents/Helpers/cloak-wallet` (built automatically on `--release` or via `--with-wallet`), `Contents/Resources/Nanocode-Licenses/{LICENSE-APACHE,LICENSE-MIT}`, and optional `Contents/Helpers/cloak-dictate`, `Contents/MacOS/cloak-handoff`, `Contents/Resources/web-tools/{cloak-web,firecrawl-local}`. All bundled helpers are signed inside-out and pinned by SHA-256 in `Contents/Resources/manifest.json` before sealing the outer `.app` bundle.
- **Icon asset:** Staged directly from `desktop/packaging/assets/icons/AppIcon.icns`.
- **Spotlight hygiene:** The temporary staging directory is always removed after installation so Spotlight indexes only `/Applications/Cloak Dev <Letter>.app`.
- **CI verification mode:** Pass `--no-install` (and optionally `CLOAK_SIGN_IDENTITY=-` for ad-hoc runners) to build, sign, probe, and validate bundle structure in an ephemeral temp directory without writing to `/Applications/`.

## Linux (`x86_64` / `aarch64`)

Use [`desktop/scripts/build_linux_dev.sh`](../scripts/build_linux_dev.sh) to build, stage, pin (`manifest.json`), and verify an isolated Linux AppDir bundle (zero GTK3 or WebKitGTK runtime dependencies):

```bash
./desktop/scripts/build_linux_dev.sh --no-install --channel dev
```

Minimal Ubuntu 24.04 images need system fonts for the first window. Install
`fonts-dejavu-core` and `fonts-dejavu-mono` alongside `libxkbcommon0`,
`libxkbcommon-x11-0` and `libxcb1`. For an isolated X11 desktop without a GPU,
use Xvfb with `libvulkan1` and `mesa-vulkan-drivers`.

Saving encrypted chats on Ubuntu also needs a session D-Bus and an unlocked
Secret Service keyring such as GNOME Keyring. Install `libsecret-tools` for
`secret-tool` and `libglib2.0-bin` for `gdbus`.

For Open Folder on a minimal X11 desktop, install `xdg-utils`, `file` and a
file manager. Check that `xdg-mime query default inode/directory` returns the
file manager’s desktop entry.

Optional inference engines have additional host requirements.

- The Linux x86_64 mlx-serve pack needs CUDA 13 and `libdns_sd.so.1`. On Ubuntu 24.04 the latter comes from `libavahi-compat-libdnssd1`.
- TensorFold 1.4.9 needs a supported CUDA device and enough locked memory for confidential mode.
  Its protected process rejects `LD_LIBRARY_PATH`, including values inherited from AppRun.

Templates live under `desktop/packaging/linux/` and are strictly split by channel so no desktop entry claims both URL schemes:

- `sh.regents.cloak.desktop` — Production desktop entry (`Name=Regents Cloak`, `Icon=sh.regents.cloak`, `StartupWMClass=sh.regents.cloak`, `MimeType=x-scheme-handler/cloak;` only).
- `sh.regents.cloak-dev.desktop` — Isolated dev desktop entry (`Name=Regents Cloak Dev`, `Icon=sh.regents.cloak-dev`, `StartupWMClass=sh.regents.cloak-dev`, `MimeType=x-scheme-handler/cloak-dev;` only, launching with `CLOAK_CHANNEL=dev`).
- `AppRun.template` — AppDir / AppImage entrypoint with zero GTK3 or WebKitGTK runtime dependencies.

Layout for `.deb`, `.rpm`, and AppDir packages:

- `/usr/bin/cloak-desktop`
- `/usr/bin/cloak-share-worker` (adjacent to `cloak-desktop`, matching `share_worker_install_dirs("linux")`)
- `/usr/lib/regents-cloak/cloak-agent` (+ `/usr/lib/regents-cloak/Nanocode-Licenses/`)
- `/usr/lib/regents-cloak/llama-runtime/llama-server` (pinned `llama.cpp b13468` + `.so` / `vulkan/` backends)
- `/usr/lib/regents-cloak/cloak-handoff`
- `/usr/lib/regents-cloak/cloak-wallet` (native Rust Clear-Sign, Safe v1.4.1, DeFi, and USB HID wallet engine)
- `/usr/lib/regents-cloak/manifest.json` (SHA-256 pins for every bundled helper plus `"channel": "dev"` or `"prod"`)
- `/usr/share/applications/sh.regents.cloak.desktop` (or `sh.regents.cloak-dev.desktop` for dev builds)
- `/usr/share/icons/hicolor/128x128/apps/sh.regents.cloak.png` (from `desktop/packaging/assets/icons/128x128.png`)
- `/etc/apparmor.d/regents-cloak`, `/usr/share/polkit-1/actions/sh.regents.cloak.policy`, and `deb-postinst.sh` (from `desktop/packaging/assets/linux/`) to reload the AppArmor `bubblewrap` userns profile on Ubuntu 24.04+ and enable Polkit presence prompts.

## Windows (`x86_64-pc-windows-msvc`)

Use [`desktop/scripts/build_windows_dev.ps1`](../scripts/build_windows_dev.ps1) to build, stage helpers, generate SHA-256 `manifest.json` pins, probe helper discovery, and optionally compile the NSIS installer:

```powershell
.\desktop\scripts\build_windows_dev.ps1 -Channel dev -NoInstall
```

Templates live under `desktop/packaging/windows/`:

- `cloak-desktop.manifest` — Per-Monitor V2 DPI, UTF-8 active code page, long-path support, and `asInvoker` execution level.
- `cloak-gpui-installer.nsi.template` — Per-user NSIS installer parameterized by `!define CLOAK_CHANNEL` (`"dev"` by default, or `"prod"` for production cutover), staging `binaries\cloak-agent.exe`, `binaries\cloak-share-worker.exe`, `binaries\cloak-handoff.exe`, `llama-runtime\llama-server.exe` (+ CPU/CRT/Vulkan `.dll`s), `Nanocode-Licenses\`, and optional `web-tools\`:
  - **Dev channel:** installs to `%LOCALAPPDATA%\Programs\Regents Cloak Dev`, registers `HKCU\Software\Classes\cloak-dev` ONLY, uses `%LOCALAPPDATA%\Regents\CloakDev` (also enforced via `"channel": "dev"` in `manifest.json` even for custom install directories), and uses dev-scoped Start Menu and Uninstall keys.
  - **Prod channel:** installs to `%LOCALAPPDATA%\Programs\Regents Cloak`, registers `HKCU\Software\Classes\cloak`, and uses `%LOCALAPPDATA%\Regents\Cloak`.
  - **Icon & installer assets:** staged from `desktop/packaging/assets/icons/icon.ico` and `desktop/packaging/assets/windows/{path.wxs,path.nsh}`.
  - **Safe uninstall:** verifies ownership of `Software\Classes\<scheme>\shell\open\command` before deleting the protocol registration, and strictly preserves all wallet vaults, ledgers, and journals.
- For MSI/WiX distribution, reuse the self-contained `HKCU` PATH registration fragment in `desktop/packaging/assets/windows/path.wxs` and Authenticode-sign both `cloak-desktop.exe` and `binaries\*.exe` before generating `manifest.json` so `WinVerifyTrust` and SHA-256 verification both succeed before spawning helpers.
