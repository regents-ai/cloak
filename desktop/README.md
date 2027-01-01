# Cloak desktop for GPUI

This Rust workspace contains the desktop app in development. See the [Cloak README](../README.md) for public installers. A screen in this branch can show a draft, a preview or a working integration. Check the operation and its result before treating it as complete.

**Choose the launch mode first.** A normal launch opens the persistent user data directory, acquires the single-instance lock and can use real local state. For a demo, use the `--fixture-pilot` command below with the matching build feature. That mode uses a temporary directory unless you supply `--db-dir`. Keep it separate from real app data. See the [entry point](crates/cloak-desktop/src/main.rs).

## Four modes in this branch

**Local AI** handles documents and proposed edits. **Private Cloud AI** adds a provider and a disclosure decision. **P2P, Onchain and AI Apps** covers compute offers, paid work and research tools. **Desktop Wallet** handles balances, approvals and recovery. Connecting a model through Cloak Incognito grants no wallet authority.

The [desktop interface](crates/cloak-desktop) calls the [shared service](crates/cloak-desktop-service). [Platform hooks](crates/cloak-platform) and [UI controls](crates/cloak-ui-kit) live separately. When checking support, distinguish an implemented path from a preview and from a public release. A provider card can exist before the chat transport works.

## Follow a task through the app

- **Check a contract.** In Files & Search, work from an approved folder. The built-in [Renewal Review recipe](crates/cloak-desktop-service/src/domains/kv_cache.rs) helps revisit the same questions across documents. Reopen the cited text after a file changes.
- **Control what carries over.** Choose **Just this chat** for temporary [AI Profile preferences](crates/cloak-desktop-service/src/domains/preferences.rs). Review any context you share with another service.
- **Review an edit.** The [Nanocode workspace](crates/cloak-desktop/src/spheres/chat.rs) separates a proposal from an applied edit. In the [offline agent demo](crates/cloak-desktop-service/src/preferences.rs), `read_file` and `propose_patch` produce a proposal. Review its diff before choosing **Apply**. If the source changed, inspect a new proposal. The [project write code](crates/cloak-desktop-service/src/domains/workspace_agent/project_commit.rs) checks the target before writing.
- **Evaluate work.** In [Taskmarket](crates/cloak-desktop/src/spheres/work/taskmarket.rs), **Open Isolated Local Chat** prepares a draft. Review the acceptance test, evidence and likely costs. A draft leaves the task unclaimed.
- **Follow a payment.** Open the simulated transfer below. If a result is unknown, check the original status before retrying. Approval, submission and confirmation are distinct events.

## Review a night of Yukon research

Open **Work → Yukon → Runs**. The newest local experiments appear first, including work outside the selected challenge. Choose **Refresh** to reread reports from this device. Search by agent, question, track, file, status or notes. **Follow** marks a reported name while the panel is open. Use **Following only** to compare several agents. Names are labels and can be shared by different agents.

Choose **Inspect** for the full question, local outcome, track and available timing information. These records are local estimates. Viewing a report does not start an agent or submit its work. If another tool wrote the report, it must use the same Cloak data directory.

## Integration guides

In Local, Cloud, Private, Work and Regents, choose the circled **i** to read about an integration without opening it. On a detail page, the shortcut shows a brief hint when there is room. Select **See an example** for a sample use, then **Back to overview** to return to the introduction. Press Escape or select Close to dismiss the guide. Examples work offline and use no account data.

Files & Search and Recipes show four steps before you approve a folder. The LoRA studio shows its steps before your first training job. Select a diagram to replay it. With reduced motion, all four steps stay still.

Choose **See an example** in Local Models, Local Library, Recipes, NEAR AI, Signer & DeFi, IMD or Phone Companion for an illustrated walkthrough. The diagram explains the sequence without performing the actions. To replay it, return to the overview and open the example again.

## Connect Visa on an Apple silicon Mac

Use a normal development launch. Each lettered GPUI build keeps its own Visa setup. The offline preview can show drafts but cannot connect.

1. Open **Work → Visa CLI Work → Overview**. Choose **Check installation** if prompted. Use **Open Settings** to reach **General → Connections**. Visa connects directly, outside Tor, and requires **All modes** with **Offline Session** off.
2. If needed, select **Install Visa CLI**. Wait for the local check of version 5.0.1. Read the terms and direct connection notice before accepting either one.
3. Choose **Verify Visa card & connect**, then **Open Visa**. Check that the browser opens at `https://app.visacli.sh`. Complete verification in the browser. Keep card details, bank codes and the one-time link out of chat.
4. Return to **Overview** and choose **Continue setup**. If the link expired, check the existing request in Visa before continuing. Choose **Refresh** and check that the same agent returns. A saved agent establishes the account link. Check card status in Visa itself.

Stop here to test the connection. Purchases are off. **Tasks → Find tasks** is a separate search. Only submit work you intend to make public. If a submission is interrupted, use **Activity → Check status** before deciding whether to continue the original request.

## Check the outcome

For a task such as improving search speed, identify the acceptance test first. Include model calls, hardware, failed attempts, network fees and review time when you compare the cost of two approaches. Count results that pass the test.

Check the outcome of each step independently. An Antseed offer can come from cached data. A local Yukon trial is still unpublished. A [wallet review](crates/cloak-desktop-service/src/domains/wallet_review.rs) can remain unresolved after approval. Preserve the attempt ID and check its status before retrying. See [wallet recovery](../docs/wallet-security.md).

## Build, Run & Test

### Quick Mac UI check

From the repository root, build the offline driver once per edit and reuse it for each window size and interaction.
The driver uses one compiler job and leaves the installed app alone. It shares compiled dependencies across checkouts
and rebuilds the changed parts of the desktop app. Each checkout gets its own executable in `desktop/target/pilot`.
Stay in one checkout between edits when possible. Switching paths can make Cargo rebuild the workspace crates.

```bash
pilot=$(desktop/scripts/build_macos_pilot.sh) || exit 1
proof=$(mktemp -d "${TMPDIR%/}/cloak-ui.XXXXXXXX")
"$pilot" --fixture-pilot --db-dir "$proof/profile" --smoke-window-json "$proof/window.json"
```

The first offline build needs the locked dependencies. If any are missing, run `(cd desktop && cargo fetch --locked)` once.
To use an existing trusted driver cache, set `CARGO_BUILD_BUILD_DIR` to its root, the directory containing `debug/`.
An explicit `CARGO_TARGET_DIR` still selects the output location and supplies the cache root unless set separately.
Keep `--fixture-pilot` on each launch. For a manual walkthrough, use `"$pilot" --fixture-pilot` with a fresh temporary profile.
Use the full Dev bundle for helpers, permissions, signing and upgrade checks.

### Verifying a beta change

For an approved verification push, use `feat/gpui-verify`. Each push runs the applicable checks and packaging commands.
On a cache miss, each Rust job saves its intermediate files for one day. Later pushes can reuse files from a
successful run of the same workflow on that branch with matching runner images, compilers and lockfiles.
Open **Restore Rust build files** and look for `Restored rust-` to confirm a hit. Cargo rebuilds changed sources.
Windows keeps its verified inference library with the compiler output. The Windows and Linux shell jobs reuse
unchanged code when they regenerate app resources. Some jobs fetch locked dependencies while unpacking their
build files. A missing or unreadable archive starts a fresh build.

Once the checks pass, fast-forward `beta` to that exact commit.
Each platform workflow links its own completed results for 24 hours. A new commit, a missing result or a manual rerun
runs the corresponding checks in full. Avoid pushing a second candidate while the first one is running.

### Full workspace checks

```bash
# Run full service recovery, lifecycle, failure-case, and GPUI Kit acceptance suites
cd desktop
cargo +1.100.1 test --locked --workspace

# Run strict clippy checks
cargo +1.100.1 clippy --locked --workspace --all-targets -- -D warnings

# Launch the interactive offline fixture pilot desktop
cargo +1.100.1 run --locked -p cloak-desktop --features fixture-pilot -- --fixture-pilot

# Run the non-interactive native window first-frame smoke check
cargo +1.100.1 run --locked -p cloak-desktop --features fixture-pilot -- \
  --fixture-pilot --smoke-window-json /tmp/cloak-gpui-smoke.json

# Run the real-OS GPUI frame latency & 20-cycle RSS benchmark
cargo +1.100.1 run --locked -p cloak-desktop --features fixture-pilot -- \
  --fixture-pilot --perf-bench-json /tmp/cloak-gpui-bench.json
```

---

## Fixture walkthrough

1. Launch with `--fixture-pilot`. The global Agent Home inbox shows strictly redacted rows (`"Wallet review requested"`) — zero amounts, recipients, addresses, or caller notes.
2. Open **`p1` (rev 7)**: inspect caller identity, network (`Offline Fixture`), recipient (`Test account B`, full selectable synthetic address), amount (`25 Demo USD`), separate fee asset (`Demo ETH`), `"Simulation unavailable"`, and disclosure (*"Who can see this?"*). Confirm there is **no execution button** (preview-only), then click **Decline** (or trigger **Simulate Rev 8 Mutation** first).
3. Trigger **Simulate Rev 8 Mutation (+1 atomic unit)**: rev 7 becomes invalid immediately, the exact change diff (`25` -> `25.000001 Demo USD`, showing all 6 decimal places) appears, prior acknowledgments are cleared, and any late rev-7 callback is ignored and logged as redacted stale.
4. Open **`p3` (Simulated Test Transfer)**: verify initial focus is NOT on confirm (pressing `Enter` does nothing), tick the explicit risk acknowledgment checkbox, click **Confirm test transfer**, then restart with the same `--db <path>` flag — exactly one confirmed result survives restart with unchanged holds.
5. Open **`p2` (Private two-transaction fixture)**: observe Tx 1 (`Submitted`) and Tx 2 (`OutcomeUnknown` displaying `"We couldn’t confirm whether it was sent. Check status before trying again."`) with zero note material and no generic retry button.
6. Switch to **Chat** or keep the streaming chat replay active throughout steps 1–5 — caret, scroll position, and responsiveness remain smooth while reviews open and mutate.
7. Open **Local → AI Profile → How I work** in the disposable profile. Edit and save a preference. In **Chat**, review **Details → Preferences used**. In **Apps**, preview sharing with Claude Code, then apply, check, and remove the copy in the isolated app home.

---

## Original pilot verification

| Platform | Build & Unit/UI Tests | Native Window Smoke | Status |
|---|---|---|---|
| macOS (Apple Silicon) | Executed locally via `cargo +1.100.1 test --locked --workspace` | Executed locally via `--smoke-window-json` | Recorded for the original pilot |
| Windows 11 (MSVC) | Pending native Windows runner | Pending native Windows runner | **NOT RUN** |
| Linux (X11 & Wayland + Vulkan) | Pending native Linux runner | Pending native Linux runner | **NOT RUN** |
