# Regents Cloak

Read and follow [AGENTS.md](AGENTS.md) before making any changes.

Quick gate checklist before pushing to `0.12.0` (`feat/gpui-unified`) or `origin/main`:
- **0.12.0 GPUI Rust rule (zero Swift):** The `0.12.0` desktop app (`desktop/crates/*`) is natively cross-platform in Rust + GPUI Kit across macOS, Windows 11, and Linux. Do **not** add or edit `.swift` files on the `0.12.0` GPUI track (enforced by `scripts/check_cloak_guards.py --no-swift` and `scripts/gpui/check_3os_unity.py --check`).
- `bash scripts/prepush_fast.sh feat/gpui-unified` (fast zero-lock cross-platform gate — zero Swift required: diff check, budgets, capability manifest, contracts, release readiness, static Cloak guards + `--no-swift`, GPUI 3-OS unity/parity/offline docs, and Rust 2024 `cargo fmt --check`)
- `cargo clippy --manifest-path desktop/Cargo.toml --locked --workspace --lib --bins -- -D warnings` (compile + strict clippy check scoped to `--lib --bins`)
- `python3 scripts/check_budgets.py` (`BUDGET_GATE_OK`; reads live `MAX_PROD_LOC` / `MAX_DESKTOP_PROD_LOC` ceilings directly from `scripts/check_budgets.py` — never duplicate numeric ceilings in docs; `total_loc` uncapped — tests, `formal/`, `app/Sources/RegentsCloak/Dev/`, and Rust `#[cfg(test)]` blocks excluded from prod)
- `python3 scripts/bench_memory.py --smoke` (all static checks `[OK]`, incl. GPUI `MemoryGovernor` wiring, `2048 MiB` VM boot / `512 MiB` idle balloon floor)
- `./formal/check.sh --require-prover` (`50` TLA+ models / `233` configs + `6` OpenShell Z3 checks + `13` Lean 4 theorems)
- `python3 scripts/check_release_readiness.py --ci` (and `--platform desktop` / `scripts/cut_release.py preflight-gpui` for `0.12.0` GPUI releases)
- `python3 scripts/verify_prod_exclusion.py --platform auto <bundle>` (enforced across macOS `Cloak.app`, Linux AppDir, and Windows GPUI bundles — `0` dev/JS/Node/ZK/GTK3/WebKitGTK artifacts)
