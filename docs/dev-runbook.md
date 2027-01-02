# Regents Cloak — Engineering Build, Evaluation & Runbook

## Mac desktop beta

For `0.12.0-beta.10`, run `python3 scripts/cut_release.py preflight-gpui 0.12.0-beta.10` at the repository root.
The desktop build reads [its own release notes](../desktop/release-notes.md). The older Mac build reads `app/release-notes.md`.

**Mac update walkthrough**

For beta 9 (2779) to beta 10 (2787), use the signed beta 9 app and its own restart path.
Pass an explicit disposable profile. Verify that the new process opens it and that its data and settings match.
Do not substitute a launcher or start the new binary by hand to claim an automatic restart.

The **starting build** controls the restart. Mac beta 6 (2705) and beta 7 (2718) use Launch Services,
which can start the replacement outside the test sandbox and drop the temporary home and profile arguments.
For an unchanged system launch, use a disposable Mac account or VM with no access to personal data.
On a shared account, block the system launcher and run the verified replacement directly inside the same
sandbox. Record that substitution. A temporary app location or a different `HOME` alone cannot isolate an update.

Use a fresh, short path for the disposable profile and pass it with `--db-dir` or `--data-dir`.
Keep the login Keychain and personal files inaccessible. Save a sample chat and leave a distinctive draft unsent.

1. Open **Cloak → Check for Updates**. Check the channel, installed build and offered build.
2. Select **Download**. Check progress, cancel once and retry. The installed build must stay unchanged.
3. Open **Checksum Verified**. Run the displayed command and compare all 64 characters with the matching filename in the release’s signed checksum list.
4. Select **Install and Restart**. Confirm Cloak reopens from the original location without a Finder window or a drag to Applications.
5. Confirm the first process exited. Check the new process's executable, profile and file restrictions.
   Verify the installed signature and both build numbers. Find the unsent draft and the same channel in the reopened app.
   Check again for updates. A bundle report alone cannot verify the reopened window or its profile.

For upgrades **from** Mac beta 1 (2581) or beta 2 (2623), the old updater still uses **Check Now** and **Download & Verify**.
Open the verified disk image, quit the old app, replace it and reopen it. The in-place flow begins once the new updater is installed.

In Quill, dock a detached chat with a draft and keep typing.
Follow the [offline forecast walkthrough](quill.md#try-the-daily-list-offline) without connecting an account.

Use an isolated profile on each system. Import disposable 0.11.x chats from Local → Archive, quit and repeat the import.
Check for duplicates and confirm that the original still opens in 0.11.x. Start a local reply, pause it in Skycloak,
then stop it and reopen the chat. Check the saved draft and the final status in both windows.

## Earlier releases

**Mac, Windows & Linux 0.11.1 (Stable release line, 2026-12-14).** Ships strict `Local only` zero-egress enforcement, OS biometric owner auth across all value-moving wallet/bridge/Taskmarket/Agent Home operations, Linux Secret Service locked-keyring protection, Cloud Audit `B1`–`B8`/`B12`/`M1`–`M8`, 23 parser resource-limit bounds, 4-language RFC 8785 JCS conformance, and Cloud Model 7-day `New` & `Private` badges.

For the Mac 0.11.0 beta, inspect a Taskmarket brief, switch networks and retry. Confirm that a missing task ID, mismatched network or absent instructions leaves the workspace unchanged. Check a successful copy and a refused copy. A workspace or launch request alone cannot prove the tool started.

For Windows and Linux 0.11.0-beta.1, open two Taskmarket drafts with the same title. Edit both and switch between them. Verify the text and attachments stay with the correct conversation.

On Mac 0.10.10 (919), check that an incomplete Taskmarket ID fails before creating files. Retry with the full ID in a disposable workspace. See [update channels](release.md#updating-cloak-on-macos). Keep the Windows and Linux package versions independent.

This runbook covers the repository layout, build/test commands, quality/memory/formal gates, and Stage 1–4 evaluation scripts for `regents-ai/cloak` (synchronized 3-OS `0.11.5` Stable + Beta line superseding `0.11.4 (1496)`).

For the Mac Stable offer, choose **Check for Updates…** on build 774 in **All modes** with each saved channel. Confirm that relaunch opens **0.10.10 (919)** and retains the chosen channel. On 919, neither feed should offer the same build again. Check the separate Beta feed and the unchanged Homebrew cask independently.

- Product overview & user guide: [README.md](../README.md)
- Desktop architecture map: [docs/tech-stack.md](tech-stack.md)
- Formal verification (`50` TLA+ models / `233` configs + `6` Z3 checks + `13` Lean 4 theorems): [formal/README.md](../formal/README.md)
- Windows & Linux parity contract: [docs/windows-plan.md](windows-plan.md)
- Product specification & gates: [docs/spec-v0.4.md](spec-v0.4.md) · [docs/plan.md](plan.md)
- Release checklist & history: [docs/release.md](release.md)

## Repository Layout

| Path | Contents |
| --- | --- |
| `app/` | macOS app (`RegentsCloak`, `CloakSupervisor`, `CloakChat`, `CloakDoor`, `CloakControl`, `CloakDarkbloom`, `CloakFFI`, `CloakWidgets`, `cloak` CLI) + `build.sh`, `release.sh`, `publish.sh`, `update-homebrew-tap.sh`, `CloakNode.entitlements` |
| `core/` | Shared Rust core workspace (`cloak-core`, `cloak-door`, `cloak-cli`, `cloak-ffi` staticlib linked by macOS) |
| `wallet/` | Sandboxed Rust `cloak-wallet` engine + isolated Privacy Pools v2 worker (`wallet/privacy-pools-worker/`, shipped strictly via on-demand Pack 3 `anon_funds_ppv2`) |
| `handoff/` | Local Go `cloak-handoff` server (Cloak Mesh SSE streaming, multi-device pairing, paired iPhone screenshot search, Tailscale persistence) |
| `windows/` | Tauri v2 + React 19 + TypeScript desktop shell for Windows 11 and Linux (`windows/src-tauri`, `windows/src`, `windows/scripts`) |
| `host/` | macOS `CloakHost` (`Virtualization.framework` NIC-less guest at `2048 MiB` demand-paged boot / `512 MiB` idle balloon, bundled `tor`, `vsock` relays) + `cloak-host` helper |
| `guest/` | Linux `arm64` & `amd64` guest (`cloak-near`, `cloak-sender`, `cloak-pay`, `cloak-runner`, `Pi`, `Node.js`, LUKS2 `pay-disk`, kernel & initramfs build) |
| `vmlx-worker/` | Pure-Swift Apple Silicon MLX + vision worker (`cloak-worker-vmlx`, on-demand Pack 2) |
| `llama-worker/` | Native Metal `llama.cpp` worker (`cloak-rewriter-llama`, `mmap` + `q8_0` KV, macOS 15 BF16 guard) |
| `nano-worker/` | Sandboxed `nanoattention` Zig+Metal speculative decoding worker (`cloak-worker-nano`) |
| `rewriter-kit/` | Shared binary framed IPC protocol (`Frames`), multi-turn `Conversation`, and `<think>` `Reply` parser |
| `formal/` | **50 Everystate TLA+ models (233 configs)**, JSONL conformance traces, **13 Lean 4 `CloakPPv2` theorems**, and **6 OpenShell Z3 containment checks** (`./formal/check.sh`) |
| `reference/` | Pinned upstream sources (`sources.json`), model pins (`models.json`), `rewriter-contract.md`, `near-pins.json`, Pi sandbox wrapper, holdout fixtures |
| `scripts/` | Build, gate, and staging scripts (`check_budgets.py`, `bench_memory.py`, `check_release_readiness.py`, `verify_prod_exclusion.py`, `build_cloak_ffi.sh`, `scripts/linux/*`, Stage 1–4 scripts) |
| `tests/` | Functional host/guest isolation checks (`uv run --with pytest`) |
| `docs/` | Spec (`spec-v0.4.md`), plan (`plan.md`), architecture (`tech-stack.md`), Windows/Linux contract (`windows-plan.md`), wallet guide (`wallet-security.md`), release log (`release.md`) |

## Mandatory Gates (Run Before Pushing to `main`)

```bash
python3 scripts/check_budgets.py          # BUDGET_GATE_OK (<= 242,000 prod LOC; tests/formal/Dev/cfg(test) uncapped; 50 TLA+ / 233 configs)
python3 scripts/bench_memory.py --smoke   # 13/13 [OK] (incl. 2048 MiB VM boot / 512 MiB idle balloon floor)
./formal/check.sh --require-prover        # EVERYSTATE_CLOAK_FORMAL_PASSED (50 TLA+ models / 233 configs + 6 Z3 checks)
python3 scripts/check_release_readiness.py --ci  # CHANGELOG, release-notes & docs/formal count parity
```

## Stage 1: Fetch & Pin Upstream Sources

Fetch pinned upstream sources into `reference/src/` (gitignored) and verify every pin:

```bash
uv run scripts/fetch_sources.py
uv run scripts/fetch_sources.py --check
uv run scripts/pin_models.py
uv run scripts/fetch_model.py small-lead-gguf-grammar
```

## Stage 2: Build Workers, Shared Rust FFI, Guest VM & Host Checks

```bash
llama-worker/install.sh
vmlx-worker/install.sh
guest/build.sh                  # arm64 (macOS) or guest/build.sh amd64 (Windows Hyper-V)
host/build.sh
./scripts/build_cloak_ffi.sh release
```

Run guest/host isolation and transport tests:

```bash
uv run --with pytest==8.4.2 pytest tests/test_tor_path.py tests/test_escape_path.py tests/test_pay_disk.py tests/test_pay_frames.py
sh guest/image/pay-disk-check.sh
sh guest/pay/check.sh
```

## Stage 3 & Stage 4: Rewriter Feasibility & Qualification

```bash
uv run scripts/stage3.py feasibility small-lead-gguf-grammar
uv run scripts/stage3.py eval01 small-lead-gguf-grammar
uv run scripts/stage4.py check EVAL02 <file>
uv run scripts/stage4.py pin EVAL02 <file>
uv run scripts/stage4.py rewrite small-lead-gguf-grammar EVAL02 <file>
uv run scripts/stage4.py rewrite small-lead-gguf-grammar EVAL03 <file>
uv run scripts/stage4.py review <file> <reference record> <candidate record>...
uv run scripts/stage4.py fidelity <file> --reference <record> --candidate <record> --key <key> --reviews <answers>
uv run scripts/stage4.py privacy <file> --reference <record> --candidate <record>
```

## App Build, CLI, AppleScript, Logs & Test Suites

Build slim production `app/build/Cloak.app` (~73 MB `.dmg`) plus all **4 required SHA-256-pinned on-demand runtime packs** (`vmlx`, `linux_vm`, Pack 3 `anon_funds_ppv2`, and Pack 4 `orbio_incognito` when standalone arm64 `CLOAK_NODE_BIN` + worker `node_modules` are present, plus optional `anon_funds_zcash`):

```bash
CLOAK_NODE_BIN="$(command -v node)" app/build.sh
python3 scripts/verify_prod_exclusion.py app/build/Cloak.app
```

Control the app via the bundled `cloak` CLI (owner-only Unix socket `~/Library/Application Support/Regents Cloak/control/cloak.sock`; never takes or prints prompt text or keys):

```bash
cloak="app/build/Cloak.app/Contents/MacOS/cloak"
"$cloak" doctor
"$cloak" start
"$cloak" status --json
"$cloak" verify-release
"$cloak" pause
"$cloak" record verify <job record.json>
"$cloak" record key
```

CLI subcommands are `status`, `start`, `pause`, `resume`, `stop`, `verify`, `doctor`, `verify-release`, `crypto-status`, `scrub`, `mcp-proxy`, `taskmarket` and `record`. (`trust`, `profile`, `inbox`, `permissions` and `demo` belong to the Windows and Linux `cloak`.)

`record verify <file> [--manifest <path>] [--json]` checks a job record from `<data folder>/job-records/` offline and prints Signed, Pinned, Altered or Unreadable, the key id and one sentence; it exits 0 for Signed or Pinned, 2 otherwise. With no `--manifest` it uses the `Contents/Resources/manifest.json` of the Cloak.app that holds this `cloak`, following the link Homebrew puts on the PATH, so a record this Mac made can say Pinned with no flag. `record key [--data-dir <dir>] [--json]` prints this Mac's record key id from the app's data folder, to compare with the key a record names, or says none exists yet; it never makes one. Both are the same as the Windows and Linux `cloak record` commands (`docs/windows-plan.md`, "Job records").

AppleScript commands (control & window focus only):

```bash
osascript -e 'tell application "Cloak" to show chat'
# Commands: start, pause, show chat, show agents, show details, show settings, show darkbloom
```

Inspect recent app logs and crash reports (default 60 minutes):

```bash
app/log.sh 60
```

Run Swift, Rust, and Windows/Linux test suites (always rebuild debug `libcloak_ffi.a` first when `core/` changed):

```bash
./scripts/build_cloak_ffi.sh debug
swift test --package-path app
cargo test --manifest-path core/Cargo.toml --workspace --all-targets
cargo test --manifest-path wallet/Cargo.toml --offline --locked -p cloak-wallet
(cd guest/near && cargo test --locked)
(cd guest/sender && cargo test)
(cd windows && pnpm build && pnpm test)
```

## Release & Publish

Every macOS, Windows, and Linux release MUST update both `CHANGELOG.md` and `regents` `platform/priv/public/changelog.json` (`/changelog/cloak`) with zero skipped versions, and run a changelog-driven docs audit across both `cloak` and `regents` `/docs/cloak` docs (`python3 scripts/check_release_readiness.py --audit-checklist --regents-dir <path-to-regents>`).

- **macOS beta releases.** Requires a clean git tree pushed to `origin/main`, Developer ID identity (`367G3Z7G3J`), Sparkle EdDSA key (`cloak` in login Keychain), Apple notary profile (`cloak-notary`), standalone arm64 `CLOAK_NODE_BIN` + `wallet/privacy-pools-worker/node_modules` + `workers/orbio-incognito/node_modules` for Packs 3 & 5 (plus `CLOAK_ZCASH_WALLET_BIN` for Pack 4 `anon_funds_zcash`), and concise `app/release-notes.md` (1–3 bullets, ≤120 chars each, ≤360 chars total). `app/release.sh` runs `scripts/check_release_readiness.py --platform macos` and `PROD_EXCLUSION_OK`, Apple-notarizes `Cloak.app`, `cloak-worker-vmlx`, Pack 3/5 `node`/addons, Pack 4 `cloak-zcash-wallet`, and the DMG, and builds Sparkle `appcast.xml` + LZMA deltas from `app/build/release-history/`. For beta builds, `app/publish.sh` publishes a GitHub prerelease and verifies the uploaded feed. Stable and Homebrew keep their current versions.

```bash
python3 scripts/check_release_readiness.py --platform macos --audit-checklist --regents-dir ../regents
CLOAK_NODE_BIN=/path/to/standalone-arm64-node ./app/release.sh --beta
./app/publish.sh
```

Review the generated `app/beta-appcast.xml` before committing it to `main`. Check the versioned DMG link, the `beta` channel and the Sparkle signature. Verify both published feeds and the signed download as described in the [release guide](release.md).

- **Windows & Linux prereleases:** Built via `.github/workflows/windows-hyperv-boot.yml` and `.github/workflows/linux-release.yml` (both gated by `scripts/check_release_readiness.py`) and published as `--prerelease --latest=false` (`windows-<ver>-beta.N`, `linux-<ver>-beta.N`) so GitHub's `Latest` feed remains pinned to macOS.
