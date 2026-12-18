# Cloak GPUI Kit Desktop Pilot (`desktop/`)

Isolated Rust `1.100.1` workspace implementing **Changes A, B, and C** of the GPUI Kit desktop refactor specification:

- **Change A (Baseline & Shell):** `gpui-kit = "=1.0.0"` (locked to `1.0.0` in `desktop/Cargo.lock`, features `gpui-pre`, `component`, `assets`, `x11`; dev `test-support`), separate `desktop/rust-toolchain.toml`, Cloak sphere navigation (`Chat`, `Local`, `Cloud`, `Apps / Agent Home`, `Private Funds`, `Work`, `Regents`, `Settings`), offline fixtures (`p1`, `p2`, `p3`, `p4`), and concurrent large streaming chat replay.
- **Change B (`wallet/clear-sign-core`):** Pure local leaf crate (MSRV `1.89`, zero network/prover/signer/OS/GUI dependencies) for checked `U256` decimal parsing/formatting, RFC 8785 JCS digests + `ApprovalBindingV3` decision-signing payloads, local EVM/Safe v1.4.1 `MultiSendCallOnly` decoding, structured plan diffs, and audience-specific projections.
- **Change C (`cloak-desktop-service` + `cloak-desktop`):** UI-agnostic Rust application service with SQLite WAL host ledger, dev-only fake custody worker (`feature = "fixture-pilot"`, unreachable in release builds), 7-step durable execution & recovery protocol, `ApprovalBindingV3` execution-time revalidation, `MemoryGovernor` single-prover quiescence coordination, lifecycle teardown, and full Decision Demo UI.
- **Change D (Read-Only Host Integration & Benchmarks):** Single-owner OS lock (`SingleInstanceLock` + second-launch activation handoff), zero-write `--readonly-host-dir` inspection (`CloakConfig`, `SignedCatalog::bundled()`, `scan_installed_models`, `OFFLINE_DATASETS_JSON`), global sphere shortcuts (`⌘⌥1`..`⌘⌥7` / `Ctrl+Alt+1`..`7`, `⌘,` / `Ctrl+,`), strict `cloak://` / `cloak-dev://` deep-link router with OAuth token redaction, platform-agnostic Tray/Menu actions, SecurityProfile/Offline update gates, redacted OS notifications, and `--perf-bench-json` real-OS frame + 20-cycle RSS measurement harness.
- **Portable Preferences (`core/crates/cloak-preferences` + Onefold v0.2.3):** MIT-licensed Onefold v0.2.3 pinned (`rev = "9eb009303b8c52dbb5ecb7f98fa38ab1f0563486"`, notice retained) providing in-memory guide frontmatter parsing with zero external apps required, budget-aware single-injection agent preference resolution, read-only Onefold folder import (excluding `references/` by default), filtered external-app sharing with exact-effect JCS digest binding + Doctor verification + marker-preserving removal, and the end-to-end **Juniper Pottery** offline fixture across **Local → AI Profile**, **Chat / Agent**, and **Connected Apps**.

> **Scope & Safety Boundary:** The pilot binary runs exclusively on an isolated temporary directory with offline fixtures. It opens no production data directory, starts no CloakDoor listener, makes no network requests, touches no OS key store, and cannot sign or broadcast live transactions.

---

## Build, Run & Test

```bash
# Run full service recovery, lifecycle, failure-case, and GPUI Kit acceptance suites
cd desktop
cargo +1.100.1 test --locked --workspace

# Run strict clippy checks
cargo +1.100.1 clippy --locked --workspace --all-targets -- -D warnings

# Launch the interactive offline fixture pilot desktop
cargo +1.100.1 run --locked -p cloak-desktop --features fixture-pilot -- --fixture-pilot

# Check entry into the first native window render
cargo +1.100.1 run --locked -p cloak-desktop --features fixture-pilot -- \
  --fixture-pilot --smoke-window-json /tmp/cloak-gpui-smoke.json

# Run the real-OS GPUI frame latency & 20-cycle RSS benchmark
cargo +1.100.1 run --locked -p cloak-desktop --features fixture-pilot -- \
  --fixture-pilot --perf-bench-json /tmp/cloak-gpui-bench.json
```

On macOS, the standalone smoke check opens a hidden native window without requesting focus.
`firstRenderEntryObserved` records whether rendering began. It cannot confirm onscreen presentation.
Explicit URLs, performance runs and activation checks keep their usual behavior.

Omit `--db-dir` and `--data-dir` to use a temporary directory.
Sharing a directory with a running instance can bring it forward and skip the smoke report.

---

## Decision Demo Walkthrough (Changes A–C)

1. Launch with `--fixture-pilot`. The global Agent Home inbox shows strictly redacted rows (`"Wallet review requested"`) — zero amounts, recipients, addresses, or caller notes.
2. Open **`p1` (rev 7)**: inspect caller identity, network (`Offline Fixture`), recipient (`Test account B`, full selectable synthetic address), amount (`25 Demo USD`), separate fee asset (`Demo ETH`), `"Simulation unavailable"`, and disclosure (*"Who can see this?"*). Confirm there is **no execution button** (preview-only), then click **Decline** (or trigger **Simulate Rev 8 Mutation** first).
3. Trigger **Simulate Rev 8 Mutation (+1 atomic unit)**: rev 7 becomes invalid immediately, the exact change diff (`25` -> `25.000001 Demo USD`, showing all 6 decimal places) appears, prior acknowledgments are cleared, and any late rev-7 callback is ignored and logged as redacted stale.
4. Open **`p3` (Simulated Test Transfer)**: verify initial focus is NOT on confirm (pressing `Enter` does nothing), tick the explicit risk acknowledgment checkbox, click **Confirm test transfer**, then restart with the same `--db <path>` flag — exactly one confirmed result survives restart with unchanged holds.
5. Open **`p2` (Private two-transaction fixture)**: observe Tx 1 (`Submitted`) and Tx 2 (`OutcomeUnknown` displaying `"We couldn’t confirm whether it was sent. Check status before trying again."`) with zero note material and no generic retry button.
6. Switch to **Chat** or keep the streaming chat replay active throughout steps 1–5 — caret, scroll position, and responsiveness remain smooth while reviews open and mutate.
7. Open **Local** (**AI Profile · How I work**): review the editable Juniper Pottery candidate (*"Save this preference?"* — `"Show the change first. Use everyday language."`, default scope `On this device · Cloak Agent`), save it (confirming zero external app files are touched), optionally select the **Writing** guide, then switch to **Chat**, run **Check Juniper Pottery**, inspect **Details · Preferences used**, verify only explicit **Apply** edits `homepage.md`, and optionally preview/apply/check/remove external sharing to Claude Code inside the isolated disposable app home under **Apps**.

---

## Platform Verification Matrix

| Platform | Build & Unit/UI Tests | Native Window Smoke | Status |
|---|---|---|---|
| macOS (Apple Silicon) | Executed locally via `cargo +1.100.1 test --locked --workspace` | Executed locally via `--smoke-window-json` | Verified in this PR |
| Windows 11 (MSVC) | Pending native Windows runner | Pending native Windows runner | **NOT RUN** |
| Linux (X11 & Wayland + Vulkan) | Pending native Linux runner | Pending native Linux runner | **NOT RUN** |
