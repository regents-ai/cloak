# Regents Cloak

Read and follow [AGENTS.md](AGENTS.md) before making any changes.

## Active 0.12.0 GPUI Track Rules (`origin/beta`)

1. **Zero Swift (`--no-swift`) & 3-OS Unity:** The `0.12.0` desktop app (`desktop/crates/*`) is natively cross-platform in Rust + GPUI Kit across macOS, Windows 11, and Linux. Do **not** add or edit `.swift` files on `0.12.0`. Never add raw `#[cfg(target_os = ...)]` or `cfg!(target_os = ...)` UI forks inside `desktop/crates/cloak-desktop/src/` — route all OS/hardware/shortcut differences through `cloak_platform::PlatformCapabilities`.
2. **No New Tests Until `0.12.0` Prod Confirmation:** Do **not** add new tests (`#[cfg(test)]`, `#[test]`, `tests/*.rs`, Swift/TS tests), do **not** run test suites (`cargo test`, `swift test`, `vitest`), and omit test-suite commands from `0.12.0` PR verification checklists unless the founder explicitly requests a specific test run. Always scope `cargo check` / `cargo clippy` to `--lib --bins` (never `--all-targets` or `--tests`).
3. **Pinned Rust Toolchain & Build Hygiene:** Pin to `desktop/rust-toolchain.toml` (`+1.100.1`), set `RUSTC_WRAPPER=""` (avoids `sccache` hangs), and keep build caches outside worktrees:
   ```bash
   RUSTC_WRAPPER="" CARGO_TARGET_DIR=/tmp/cloak-gpui-swarm-target \
     cargo +1.100.1 clippy --manifest-path desktop/Cargo.toml --locked --workspace --lib --bins -- -D warnings
   ```
4. **Top Automated Guard Tripwires (`scripts/check_cloak_guards.py`):**
   - **Public copy (`public-copy`):** Never put `"fail-closed"` / `"fail closed"` / `"fails closed"` / `"failing closed"` in public docs, changelogs, release notes, or user-facing UI strings; describe concrete behavior in plain English (e.g., *"blocks spending until the ledger is verified"*).
   - **Zero LOC gaming (`loc-gaming`) & `#[allow(` ratchet:** Keep added production lines `<= 140` chars, max 1 `pub` struct field per line, zero semicolon-packed lines, never move/delete existing `#[cfg(test)]` blocks, and never add `#![allow(`/`#[allow(` suppressions — fix the underlying clippy/dead-code lint instead.
   - **GPUI security & UI kit (`security-tripwire`, `god-file-guard`):**
     - External URLs: never call raw `cx.open_url(...)`, `Command::new("open"|"xdg-open")`, or `webbrowser::open`; use `open_external_url_confirm_dialog(...)` or `open_shared_external_browser_confirm(...)`.
     - HTTP clients: never call raw `reqwest::Client::new()` or `reqwest::Client::builder()` outside sanctioned transport helpers; use `cloak_core::integration_kit::IntegrationHttp` (obeying `LocalOnly` / `AnonCloud` Tor / `PrivateCloud`).
     - Shared UI kit: never define bespoke local helpers (`fn render_info_card`, `kv_field_row`, `copy_button`, `status_pill`, `posture_banner`, `modal_shell`, `card_shell`) under `desktop/crates/cloak-desktop/src/spheres/**` — import shared primitives from `cloak_ui_kit` (`desktop/crates/cloak-ui-kit/CATALOG.md`) and avoid colored pill/badge soup (never cluster metadata tags like `Chain 8453`, `Source-observed`, `Local Trusted`).
     - God files: never add `> 80` net lines to monitored god files (`workspace_agent.rs`, `models_swarm.rs`, `custody_bridge.rs`, `spheres/work/state.rs`, `workspace.rs`); extract a dedicated submodule and add only a thin dispatch entry.
   - **Single-source metadata & MCP authz (`metadata-parity`):**
     - Never duplicate numeric `MAX_PROD_LOC` / `MAX_DESKTOP_PROD_LOC` ceilings in docs (reference `scripts/check_budgets.py` dynamically).
     - Never hardcode `NN TLA+` counts in UI strings (read from `reference/formal-catalog.json`).
     - New domains in `reference/mcp-authz-matrix.v1.json` MUST set `"remoteAllowedByDefault": false` with `"explicitRemoteAllowlist": []` unless explicitly security-reviewed.
     - Repo-wide exhaustive enum/struct sweep: when modifying shared enums/structs (`DoorRoute`, `WalletKind`, `ReceiptEntry`, `PolicySnapshot`, `ChatTurnRequest`), grep and update every match/constructor across `core/`, `desktop/`, `wallet/`, `windows/`, `handoff/`, and `guest/` (never hide drift with `_ =>`).
   - **Release notes (`check_release_readiness.py`):** `desktop/release-notes.md` / `app/release-notes.md` require version on line 1 and **1–3 concise plain-English bullets, `<= 120` chars each, `<= 360` chars combined**, obeying 4-state honesty (`implemented != enforced` per `reference/capability-manifest.v1.json`).
   - **State-machine, UX & Mac ops invariants:** Keep reads (`open`/`list_*`) strictly side-effect free (crash recovery runs explicitly at startup only); commit async updates field-scoped after `.await` (never read-await-write whole structs); guard BOTH state writes AND toasts behind a monotonic generation token captured before `.await`; keep one global Security Profile (never per-app network dropdowns); show full untruncated GitHub download URLs and keep download/update banners anchored across all 4 states (`Actionable -> Downloading/Verifying + Cancel -> Failed + Retry -> Verified + Dismiss`); never delete `release-warm` build intermediates (`app/.build`, `desktop/target`, `core/target`, `wallet/target`, `app/build/release/`); build `0.12.0` GPUI macOS dev apps with `./desktop/scripts/build_macos_dev.sh <Letter>` and prune stopped older same-track builds via `lsregister -u` + removing staging copies; keep edits scoped (never create an unrelated `CHANGELOG.md`).

## Quick Gate Checklist (`origin/beta` or `origin/main`)

- `bash scripts/prepush_fast.sh origin/beta` (fast zero-lock cross-platform gate — zero Swift required: diff check, budgets, capability manifest, contracts, release readiness, static Cloak guards + `--no-swift`, GPUI 3-OS unity/parity/offline docs, and Rust 2024 `cargo fmt --check`)
- `RUSTC_WRAPPER="" CARGO_TARGET_DIR=/tmp/cloak-gpui-swarm-target cargo +1.100.1 clippy --manifest-path desktop/Cargo.toml --locked --workspace --lib --bins -- -D warnings`
- `python3 scripts/check_budgets.py` (`BUDGET_GATE_OK`; reads live `MAX_PROD_LOC` / `MAX_DESKTOP_PROD_LOC` ceilings directly from `scripts/check_budgets.py` — never duplicate numeric ceilings in docs; `total_loc` uncapped — tests, `formal/`, `app/Sources/RegentsCloak/Dev/`, and Rust `#[cfg(test)]` blocks excluded from prod)
- `python3 scripts/bench_memory.py --smoke` (all static checks `[OK]`, incl. GPUI `MemoryGovernor` wiring, `2048 MiB` VM boot / `512 MiB` idle balloon floor)
- `./formal/check.sh --require-prover` (`50` TLA+ models / `233` configs + `6` OpenShell Z3 checks + `13` Lean 4 theorems)
- `python3 scripts/check_release_readiness.py --ci` (and `--platform desktop` / `scripts/cut_release.py preflight-gpui` for `0.12.0` GPUI releases)
- `python3 scripts/verify_prod_exclusion.py --platform auto <bundle>` (enforced across macOS `Cloak.app`, Linux AppDir, and Windows GPUI bundles — `0` dev/JS/Node/ZK/GTK3/WebKitGTK artifacts)
