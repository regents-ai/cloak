# Cloak GPUI Desktop Packaging (macOS, Linux, Windows)

Cross-platform packaging templates and build automation for the native GPUI Kit (`desktop/`) shell with strict side-by-side isolation between production (`cloak://`) and dev (`cloak-dev://`) channels.

## macOS (`arm64`)

Use [`desktop/scripts/build_macos_dev.sh`](../scripts/build_macos_dev.sh) with a mandatory single uppercase letter (`A`–`Z`) to build, sign, verify, and install an isolated `Cloak Dev <Letter>.app` bundle:

```bash
./desktop/scripts/build_macos_dev.sh S
```

- **Bundle identity & scheme isolation:** `CFBundleDisplayName=Cloak Dev <Letter>`, `CFBundleIdentifier=sh.regents.cloak.dev.<letter>`, and `CFBundleURLSchemes=["cloak-dev"]` ONLY (reserving `cloak://` exclusively for production `/Applications/Cloak.app`).
- **Data directory isolation:** Automatically resolves to `~/Library/Application Support/Regents Cloak GPUI Dev <Letter>` when launched from a dev `.app` bundle (without touching production `~/Library/Application Support/Regents Cloak`).
- **Staged helpers:** `Contents/Helpers/cloak-agent`, `Contents/Helpers/cloak-share-worker`, `Contents/Helpers/cloak-wallet` (built automatically on `--release` or via `--with-wallet`), and optional `Contents/Helpers/cloak-dictate` (when prebuilt). All bundled helpers are signed inside-out and pinned by SHA-256 in `Contents/Resources/manifest.json` before sealing the outer `.app` bundle.
- **Spotlight hygiene:** The temporary staging directory is always removed after installation so Spotlight indexes only `/Applications/Cloak Dev <Letter>.app`.
- **CI verification mode:** Pass `--no-install` (and optionally `CLOAK_SIGN_IDENTITY=-` for ad-hoc runners) to build, sign, probe, and validate bundle structure in an ephemeral temp directory without writing to `/Applications/`.

## Linux (`x86_64`)

Templates live under `desktop/packaging/linux/` and are strictly split by channel so no desktop entry claims both URL schemes:

- `sh.regents.cloak.desktop` — Production desktop entry (`Name=Regents Cloak`, `Icon=sh.regents.cloak`, `StartupWMClass=sh.regents.cloak`, `MimeType=x-scheme-handler/cloak;` only).
- `sh.regents.cloak-dev.desktop` — Isolated dev desktop entry (`Name=Regents Cloak Dev`, `Icon=sh.regents.cloak-dev`, `StartupWMClass=sh.regents.cloak-dev`, `MimeType=x-scheme-handler/cloak-dev;` only, launching with `CLOAK_CHANNEL=dev`).
- `AppRun.template` — AppDir / AppImage entrypoint with zero GTK3 or WebKitGTK runtime dependencies.

Layout for `.deb`, `.rpm`, and AppDir packages:

- `/usr/bin/cloak-desktop`
- `/usr/bin/cloak-share-worker` (adjacent to `cloak-desktop`, matching `share_worker_install_dirs("linux")`)
- `/usr/lib/regents-cloak/cloak-agent`
- `/usr/lib/regents-cloak/cloak-wallet` (native Rust Clear-Sign, Safe v1.4.1, DeFi, and USB HID wallet engine)
- `/usr/lib/regents-cloak/manifest.json` (SHA-256 pins for every bundled helper plus `"channel": "dev"` or `"prod"`)
- `/usr/share/applications/sh.regents.cloak.desktop` (or `sh.regents.cloak-dev.desktop` for dev builds)
- `/usr/share/icons/hicolor/128x128/apps/sh.regents.cloak.png` (from `windows/src-tauri/icons/128x128.png`)
- Reuse `/etc/apparmor.d/regents-cloak` and `/usr/share/polkit-1/actions/sh.regents.cloak.policy` from `scripts/linux/` for `bubblewrap` userns confinement and Polkit presence prompts.

## Windows (`x86_64-pc-windows-msvc`)

Templates live under `desktop/packaging/windows/`:

- `cloak-desktop.manifest` — Per-Monitor V2 DPI, UTF-8 active code page, long-path support, and `asInvoker` execution level.
- `cloak-gpui-installer.nsi.template` — Per-user NSIS installer parameterized by `!define CLOAK_CHANNEL` (`"dev"` by default, or `"prod"` for production cutover):
  - **Dev channel:** installs to `%LOCALAPPDATA%\Programs\Regents Cloak Dev`, registers `HKCU\Software\Classes\cloak-dev` ONLY, uses `%LOCALAPPDATA%\Regents\CloakDev` (also enforced via `"channel": "dev"` in `manifest.json` even for custom install directories), and uses dev-scoped Start Menu and Uninstall keys.
  - **Prod channel:** installs to `%LOCALAPPDATA%\Programs\Regents Cloak`, registers `HKCU\Software\Classes\cloak`, and uses `%LOCALAPPDATA%\Regents\Cloak`.
  - **Safe uninstall:** verifies ownership of `Software\Classes\<scheme>\shell\open\command` before deleting the protocol registration, and strictly preserves all wallet vaults, ledgers, and journals.
- For MSI/WiX distribution, reuse the `HKCU` PATH registration fragment in `windows/src-tauri/installer/path.wxs` and Authenticode-sign both `cloak-desktop.exe` and `binaries\*.exe` before generating `manifest.json` so `WinVerifyTrust` and SHA-256 verification both succeed before spawning helpers.
