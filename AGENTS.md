# Regents Cloak: agent instructions

`regents-ai/cloak` is a **public MIT-licensed** repository. Never commit secrets, personal filesystem paths (`/Users/...`), `.env*` contents, or unaudited claims.

## Skills & workflow

Start Regent work with the workspace workflow skill when present. Load the relevant skills for the surface you touch:

| Skill | Load for | Spec / repo limits that win over the skill |
| --- | --- | --- |
| `write-swift` | All Swift changes (`app/`, `host/`, `vmlx-worker/`, `nano-worker/`, `rewriter-kit/`) | Swift 6.2 strict concurrency; keep targets clean under `-Xswiftc -DDARKBLOOM` |
| `macos-patterns` | Menu bar, activation policy, windows, launch at login, Keychain | Start at login stays optional and keeps a deliberate pause (`spec-v0.4.md` §7) |
| `macos-build` | Compile checks through `swift build` / `xcodebuild` | Build one at a time, niced, through `/tmp/cloak-build.lock` |
| `macos-settings-ui` | Settings, Activity, Funds, Updates, Recovery windows | Few words on screen; technical detail only on demand |
| `macos-notch-ui` | Running/paused indicator beside the menu-bar control | Menu-bar control stays primary; indicator never shows prompts or amounts |
| `macos-auto-update` | Sparkle 2 (`2.8.1`) feed & deltas | `UPD01–UPD02`, `NET09`: update checks are maintenance traffic, carry zero task content, and never silently resume spending |
| `macos-release` | Signed, Apple-notarized macOS releases (`app/release.sh` + `app/publish.sh`) | Single signed macOS release owner (`v090-integration`); Developer ID signing & notarization require explicit founder go |
| `tauri-v2`, `linux-desktop-patterns`, `linux-kvm-and-release` | Windows & Linux Tauri v2 shell (`windows/`), `core/`, Linux sandboxing & packaging | Follow `docs/windows-plan.md` contracts and `GLIBC <= 2.39` floor |

Interface copy also follows `better-writing`, `better-accessibility`, and `apple-design`.

## Current Architecture (`0.10.6 Beta`)

- **macOS native app (`app/`, `host/`, `vmlx-worker/`, `llama-worker/`, `nano-worker/`, `rewriter-kit/`):** SwiftUI + AppKit menu-bar app (Rex-style 10-pane Settings with Tor in General and round menu-bar onion toggle, 6-tag mode-first Cloud privacy taxonomy across 13 providers, full clickable download source URLs, native Secrets & SSH Broker via `nearai/op-broker`, Private Data Mask, Local Work Darkbloom + Taskmarket Waves 1–3), `Virtualization.framework` NIC-less Linux arm64 microVM (`2048 MiB` demand-paged boot RAM / `512 MiB` idle virtio-balloon floor), 3 sandboxed local inference workers, and slim `.dmg` + 5 SHA-256-pinned on-demand runtime packs (`vmlx`, `linux_vm`, Apple-notarized `anon_funds_ppv2`, Apple-notarized `anon_funds_zcash`, and Apple-notarized `orbio_incognito`).
- **Shared Rust core (`core/crates/{cloak-core,cloak-door,cloak-cli,cloak-ffi}`):** Single source of truth for `PrivacyShield` (Private Data Mask + 3-layer Two-Way Disclosure Firewall), `Firewall`, `MCPFirewall`, `Vault`, `RAG`, `SpendGuard`, `ShieldedGrantLedger`, `SecretsBroker`, `Taskmarket`, `siwa_identity` (native SIWA identity, pairing & grant-controlled typed signing), `sidecar_integrity` (SHA-256 manifest + Windows Authenticode verification), OS keyring `SecretStore` (macOS Keychain / Linux Secret Service / Windows DPAPI), `MemoryGovernor`, `SecurityProfile`, Anthropic/OpenAI/Responses/Decisions/Embeddings translation, `RegentsAccount`, Hyper-V/Firecracker VM helpers, and `libcloak_ffi.a` linked by macOS.
- **Shielded Wallet & Cloak Private Funds (`wallet/`):** Sandboxed Rust `cloak-wallet` engine + isolated Node.js Privacy Pools v2 worker (`wallet/privacy-pools-worker/`, delivered strictly via on-demand Pack 3 `anon_funds_ppv2`, NEVER bundled in `Cloak.app`) + `SM-1`–`SM-7` anti-footgun guardrails + isolated Zcash Testnet Beta worker (`anon_funds_zcash`).
- **Cloak Mesh & Handoff (`handoff/`):** Local Go `cloak-handoff` server for SSE streaming, multi-device pairing, paired iPhone screenshot search, Mobile Companion Taskmarket API, and Tailscale persistence.
- **Windows 11 & Linux Desktop (`windows/`):** Tauri v2 + React 19 + TypeScript shell over `core/`, with Windows Hyper-V `amd64` Sealed VM (`2048 MiB` overcommit boot / `512 MiB` idle / `256 MiB` min), native Secrets & SSH Broker (Named Pipe + Windows Hello / `SO_PEERCRED` + Polkit/PAM), and Linux `bubblewrap` + Landlock + `systemd --user` + D-Bus + `.deb`/`.rpm`/`.AppImage` packaging.

## Mandatory Quality, Budget & Security Gates

Run every applicable gate before pushing to `main`:

1. **LOC & Formal Budget Gate (`scripts/check_budgets.py`):** Must report `BUDGET_GATE_OK`. Hard ceilings: **`<= 279,000` total tracked LOC** and **`<= 236,500` non-test prod LOC**, plus all formal models intact (**43 TLA+ models / 199 configs**).
2. **Memory & Sealed VM Floor Gate (`scripts/bench_memory.py --smoke`):** Must report **13/13 `[OK]`**. Permanently enforces:
   - macOS Sealed VM boots at **`>= 2048 MiB`** (`Guest.defaultMemorySize = 2048 << 20`) with **`>= 512 MiB`** idle virtio-balloon floor (`Guest.idleBalloonTargetBytes = 512 << 20`) so Linux's 50%-RAM `tmpfs` cap (`1024 MiB`) never hits `ENOSPC` unpacking the ~285 MiB initrd during `/init` `switch_root`.
   - Windows Hyper-V boots at **`2048 MiB`** (`AllowOvercommit: true`) with `512 MiB` idle / `256 MiB` min dynamic memory.
   - `MemoryGovernor` 120s idle eviction + mutual exclusion, `mmap` + `q8_0` KV, lazy Tauri windows + 30s tray WebView hibernation, lazy `credits.json`, and ephemeral Privacy Pools worker reaping.
3. **Formal Verification Gate (`./formal/check.sh --require-prover`):** All **43 Everystate TLA+ models (199 configs)**, **6 decisive OpenShell Z3 containment checks** (`0` undecided), and **13 Lean 4 `CloakPPv2` theorems** (`0` `sorryAx`) must stay green (`EVERYSTATE_CLOAK_FORMAL_PASSED`).
4. **Production Exclusion Gate (`scripts/verify_prod_exclusion.py`):** Run automatically inside `app/release.sh` (`PROD_EXCLUSION_OK`). Enforces `0` dev testchain (`cloak-wallet-testchain`), Node/Bun runtimes, JS SDK bundles, `.zkey`/`.wasm` proving artifacts, PQ-Frames, LeanPCS, or WHIR binaries inside production `Cloak.app`.
5. **Release Changelog & Docs Readiness Gate (`scripts/check_release_readiness.py`):** Run automatically inside `app/release.sh`, `.github/workflows/linux-release.yml`, and `.github/workflows/windows-hyperv-boot.yml` (and runnable anytime with `--audit-checklist` / `--regents-dir <path>`). Enforces that every release version has a complete `CHANGELOG.md` entry, up-to-date repo docs & formal counts, and concise `app/release-notes.md`.
6. **Chaos & Hostile-World Testing:** Exercise CloakDoor, wallet, and sandbox invariants with deterministic local chaos suites (`HostileChaosHarnessTests`, `ShieldedWalletChaosTests`, `regents defend` chaos recipes) strictly against isolated temp directories and loopback stand-ins — never live user profiles, Keychain items, or real funds.
7. **FFI Sync Before `swift test`:** Whenever `core/` changes, rebuild `./scripts/build_cloak_ffi.sh debug` before `swift test --package-path app` (and `app/build.sh` rebuilds `release` automatically).

## Core Engineering & Honesty Rules

- **4-state honesty (`spec A19`):** Keep **implemented != released != active != enforced** strictly distinct in code, UI copy, docs, and status output. Never write "protected", "private", "audited", or "equivalent" beyond what verified gates establish.
- **No fallback, ever (`spec REF04`):** When a model, daemon, sandbox, Tor circuit, oracle, spend ledger, or payment prerequisite fails, affected work stops fail-closed.
- **Prevent known click errors (standing UX rule):** Never leave a button or flow enabled to fail with a predictable error after the user clicks it. Either resolve the missing prerequisite inline inside the triggered flow with live progress (e.g., downloading an uninstalled runtime pack inside the wallet-creation modal and auto-continuing once verified), or disable the control upfront with a clear inline explanation of what must be fixed first.
- **Full download URLs everywhere (standing UX rule):** Every download shown anywhere in the app (runtime packs, ZK circuits, local models, adapters, offline voices, offline datasets, and updates) MUST show its full, untruncated clickable source/GitHub URL right beside the download control or progress bar.
- **Never vanish in-flight downloads, updates, or security actions (standing UX rule):** Never gate a banner, card, modal, or section solely on its pre-click trigger state (e.g., `if !stalePacks.isEmpty` where clicking **Update All** flips `.stalePin` → `.downloading` and unmounts the entire section). Every user-initiated download/update/verification surface MUST stay visibly anchored across all four states: **Actionable → In-flight progress (bytes/%) + phase (`Verifying SHA-256…`) + Cancel + full URL → Failed + Retry → Verified completion confirmation with Dismiss**.
- **Rewriter contract:** The prompt rewriter (`llama-worker/`, `Qwen 3.5 9B`) follows `reference/rewriter-contract.md` and `docs/plan.md` decision 6; never swap models or add silent fallback paths. Model files load only from verified local pins in `reference/models.json`.
- **Development stand-ins:** Fixture payments, test chains, and experimental dev prototypes stay gated behind dev flags (`-DCLOAK_SHIELDED_WALLET_DEV`) and never ship in a production manifest.
- **Real funds & wallets:** Any real-money mainnet/L2 funding, transfer, or hardware wallet execution requires explicit founder go.
- **Tooling & hygiene:** Run Python through `uv` (or `python3` for stdlib-only gate scripts). Never read `.env*` files. Delete nothing you did not make; stop only processes you started by PID (never kill the user's running production `Cloak.app`). Check free RAM and disk before large builds or downloads, and clean temporary build caches (`app/.build`, `core/target`, `wallet/target`) after verification while preserving `app/build/release-history/` DMGs and `host/.build/tor/`.

## Git, CI & Release Coordination

- **Worktrees:** Never edit the primary checkout directly when working in parallel; use dedicated git worktrees under `<workspace>/worktrees/cloak/`.
- **Cloak Dev builds (`Cloak Dev <Letter>.app`):** Every agent-built macOS dev app MUST carry a single uppercase letter label (`A`–`Z`) via `./app/build.sh dev <Letter>` (or `CLOAK_DEV_LABEL=<Letter> ./app/build.sh dev`), producing `Cloak Dev <Letter>.app` (`CFBundleDisplayName` = `Cloak Dev <Letter>`, `CFBundleIdentifier` = `sh.regents.cloak.dev.<letter>`). Check `/Applications/Cloak Dev*.app` to reuse your own lane's letter or pick the next unused letter, remove the worktree copy (`app/build/Cloak Dev*.app`) after installing to `/Applications/` so Spotlight never shows duplicate icons, never install an unlabeled `Cloak Dev.app`, never touch `/Applications/Cloak.app` or another agent's letter, and report your letter to the user.
- **Commits & Changelog:** Commit concise, scoped changes with a clear why, update `CHANGELOG.md` for user-visible changes, and push cleanly to `origin/main` once local gates pass.
- **CI discipline (zero tight loops):** Never run `gh run watch` loops or tight polling scripts. Use sparse one-shot `gh run list` / `gh run view` checks (and note workflows use `concurrency: cancel-in-progress: true` per ref — avoid stomping an active release commit's CI).
- **Release ownership & mandatory Changelog + Docs Audit (all platforms):**
  - **Every release (macOS, Windows, and Linux) MUST:**
    1. **Update both changelogs with zero skipped versions:** add a complete `## v<VERSION> (Beta) — YYYY-MM-DD` section to `cloak/CHANGELOG.md` AND a matching entry in `regents` `platform/priv/public/changelog.json` (`/changelog/cloak`, verified via `cloak_hardening_test.exs`).
    2. **Perform a real changelog-driven docs audit for the released version:** walk every bullet in the release's changelog (`python3 scripts/check_release_readiness.py --audit-checklist --regents-dir <path-to-regents>`), inspect whether each change requires updating existing pages or adding helpful new documentation across BOTH `cloak` (`README.md`, `AGENTS.md`, `CLAUDE.md`, `docs/{dev-runbook,release,tech-stack,wallet-security,shielded-wallet-privacy-model,zcash-wallet}.md`, `formal/{README,STATUS,TRUST,CLAIMS.json}`) AND `regents` (`platform/priv/public/docs/cloak/**/*.md`, `platform/lib/regents_web/public_documents.ex` `@cloak_docs_release`, `platform/lib/regents_web/cloak.ex`), and apply those updates before publishing.
  - **macOS signed/notarized releases** (`app/release.sh` -> `app/publish.sh`, `appcast.xml`, `regents-ai/homebrew-tap`) have a single active owner (`v090-integration`) and require explicit go-ahead. `app/release.sh` runs `scripts/check_release_readiness.py --platform macos` (enforcing concise `app/release-notes.md` 1–3 bullets ≤120 chars each / ≤360 chars total, `CHANGELOG.md`, and repo docs/formal freshness) plus `verify_prod_exclusion.py` and 4 required runtime packs, followed by full 8/8 live post-release verification against the downloaded DMG.
  - **Windows & Linux releases** publish as GitHub prereleases (`windows-<ver>-beta.N`, `linux-<ver>-beta.N` with `--prerelease --latest=false`) so GitHub's `releases/latest/download/appcast.xml` and `Regents-Cloak.dmg` remain pinned to macOS `Latest`, and run `scripts/check_release_readiness.py --platform windows|linux` in CI.
- **Progress & Specs:** Contract in [docs/spec-v0.4.md](docs/spec-v0.4.md); historical stage progress in [docs/plan.md](docs/plan.md); cross-platform parity in [docs/windows-plan.md](docs/windows-plan.md).

## Integration review

Use [INTEGRATIONS.md](INTEGRATIONS.md) for external services, networks, protocols, local runtimes, applications, and Regents products that Cloak uses or may integrate with. During an integration review, follow its two-stage daily review procedure: compare exact upstream diffs against Cloak's actual code/contracts, keep integration status separate from capability evidence, and include a falsifiable overturn condition on every actionable finding. Keep routine check state outside `INTEGRATIONS.md` (e.g., `var/integration-review/state.json`). Research does not authorize implementation or spending; implementation follows this repository's existing workflow and task authorization.
