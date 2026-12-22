# Release plan & historical release log

**[Mac 0.11.12 Stable](https://github.com/regents-ai/cloak/releases) · Stable release (2026-12-22).** Adds Arcium Blackthorn Direct CVM API mode (default, Intel TDX + Blackwell B300) with DeepSeek V4.1 Flash 1214 alongside Local CLI Bridge mode, Boundless `ZDR` privacy tagging, and Antseed Colony Join shell-var/`.zip` import fixes + universal Back arrow (`←`).

**[Mac 0.11.11 Stable + Beta](https://github.com/regents-ai/cloak/releases) · Synchronized Stable + Beta feed (2026-12-21).** Ships 17 audited integration, privacy, local-inference, and native wallet-signer lanes atop `0.11.10`: Arcium Blackthorn GPU-only CC + Sigstore/Rekor verification, Monerium SEPA Instant ↔ EURe with OAuth PKCE & 1-click Cloak Wallet EIP-191 clear-signing, NostrFace BIP-340/BEP-52 decentralized model catalog, Adaptive KV-Spill & speculative speed-guard local inference, Native Wallet-Signer USB HID & Safe passkey upgrades, Cloak Agent v1 structured tool hardening, Aztec/Zama/SEAL private rail upgrades, Darkbloom/NEAR broker, Taskmarket/Visa/Pearl/Bio/IMD/POIDH/Yukon upgrades, and 10-screen `/break-ui` responsive & 70x Yukon virtualization fixes. Windows and Linux published installers remain on their live prerelease tracks.

**[Mac 0.11.10 Stable + Beta](https://github.com/regents-ai/cloak/releases) · Synchronized Stable + Beta feed (2026-12-21).** Ships Multi-Tier Cloud Waterfall routing with drag-to-reorder, Fill first / Round robin / Weighted round robin (`1x–10x`), per-provider mute, automatic exponential cooldowns (`15s → 60s → 180s`), and subagent-safe session affinity; GPT-6.3 Astra Persistent Mode streaming and 1-click Codex / Claude Code / Pi subagent delegation; unified Connected Apps (`1 USDC` default Base `x402` per-request cap) and streamlined top-3 menu bar controls; the 7-chapter Beginner Mode Quickstart Gallery (Welcome Tour & Settings → General); and cross-OS Network Watcher leak alert toasts with pre-filled bug reports. Windows and Linux published installers remain on their live prerelease tracks.

**Mac 0.11.9 Stable + Beta (1704, 2026-12-21).** Hardens Boundless Base x402 confirmation and refund reconciliation across restarts (multi-RPC failover, OP Stack `safe` block checks, idempotent `SpendLedger` refund credits, and interactive Keychain unlock), aligns Chat Guarantees, Direct HTTPS, API-key billing, Boundless Tour, Tempo Refresh, Connected Apps, and offline/Paranoid states, and backports dual human/agent `SettingSpec`, OpenFace Batch 3 SSRF/download hardening, and bounded 16 MiB store reads.

**Mac 0.11.8 Beta (1685, 2026-12-20).** Boundless adds per-request x402 payments in native USDC on Base mainnet, interactive Base x402 & Tempo MPP Tour, and desktop-native upgrades across Boundless, Visa, Antseed, Darkbloom, Yukon, and Pearl. Tempo still uses a USDC.e deposit. Chat shows the upfront payment, estimated cost and expected refund. Connected Apps default to individual approvals. A separate one-hour limit can cover one app, task and model. [Base activity](wallet-security.md#boundless-payments-on-base) shows the reply, payment and refund status after an interruption.

Only the Mac Beta feed is in scope. Stable stays at `0.11.7 (1636)`. GitHub Latest, Homebrew and the Windows and Linux downloads stay unchanged.

**[Mac 0.11.7 Stable + Beta](https://github.com/regents-ai/cloak/releases) · Synchronized Stable + Beta polish feed (2026-12-17).** Hover-only Sphere Gallery cards (pin, matching-hitbox external link arrow, Open) with always-visible blue pinned corner notch, `Pinned`-only Work sidebar with blue notification dot jumping to the first pending proposal, updated Antseed Colony & Pearl inference copy, and UI polish atop `0.11.6 (1634)`. Windows/Linux remain on `0.11.5` Beta prereleases.

**[Mac, Windows & Linux 0.11.6 Stable + Beta](https://github.com/regents-ai/cloak/releases) · Synchronized Stable + Beta feed (2026-12-17).** Synchronized `origin/main` == `origin/beta` pre-GPUI code-freeze release bumping all 3 OS manifests to `0.11.6` atop `0.11.5 (1517)` with 19 merged lanes: Pearl 10x, Antseed 10x, Arcium Blackthorn (+5 MCP), MegaETH Gray.ai (+4 MCP, Cloud & Work), NEAR AI 10x, Venice 10x, Malibu 10x (+2 MCP), Arkhai SCM 10x, Bio & Molecule 10x, Monerium SEPA/EURe (+4 MCP), Gnosis VPN (+4 MCP), Aztec/zk.money Revolut zkTLS handoff, Tacit/STARFISH 10x (+1 MCP), SIWA MCP (+4 MCP), Privacy Pools v2 ENSIP-10 & `21` Lean 4 `CloakPPv2` theorems + RAILGUN hardening, uncensored model filter & OrcaRouter MLX, macOS feedback acknowledgement notifications, legacy Hermes/Door reconciliation, Taskmarket Visa TAP & Work → Visa, 14 patched dependency CVEs, `165` MCP tools across `23` domains, `22` route definitions (`1` local + `21` cloud across `20` provider groups), and `50` Everystate TLA+ models / `233` configs. Spotlight integrations: Darkbloom, Antseed, Pearl, Taskmarket, Yukon, POIDH, NEAR, Venice, Zcash, RAILGUN, Zama, and Surplus. Published Windows and Linux prereleases remain on their live tags until `windows-0.11.6` / `linux-0.11.6` publish, and Aztec, PQAI, SEAL, Tacit, Zama, and Zcash mainnet locks remain active.

**[Mac, Windows & Linux 0.11.5 Stable + Beta](https://github.com/regents-ai/cloak/releases) · Synchronized Stable + Beta feed (2026-12-16).** Synchronized `origin/main` == `origin/beta` release bumping all 3 OS manifests to `0.11.5` atop `0.11.4 (1496)` (Cloak Agent v1 with native `llama-worker` structured tool calling across all 10/10 `.llama` models + live `PolicyEpoch` sync + monotonic `(generation, revision)` snapshots, Taskmarket 10x Workbench with Action-Graph readiness + native virtualized scrolling + P0–P2 state-machine fixes, Privacy Shield / `mcp-proxy` / `mcp-bridge` / coding agent wirers P0–P1 hardening, split legacy + desktop GPUI LOC budgets, and `50` Everystate TLA+ models / `233` configs). Published Windows and Linux prereleases remain on their live tags until `windows-0.11.5` / `linux-0.11.5` publish, and Aztec, PQAI, SEAL, Tacit, and Zama mainnet locks remain active.

**[Mac, Windows & Linux 0.11.4 Stable + Beta](https://github.com/regents-ai/cloak/releases) · Synchronized Stable + Beta feed (2026-12-16).** Synchronized `origin/main` == `origin/beta` release bumping all 3 OS manifests to `0.11.4` atop `0.11.3 (1474)` (6-sector Apps Radial Command Wheel with strict Offline guards & cleaner native icon, Wave C virtualized POIDH/Pearl/Yukon lists with inline filters and concurrency/residency/sync fixes, `0.0px` `320px` flagship responsive layouts across 56 snapshots, Antseed/pack `WriteDrafts` & principal binding, `SandboxedLinePipe` child reaping & Zcash Tor teardown fixes, `-4,407` lines of cross-repo deduplication, zero Rust `1.100.1` wallet warnings, tightened diff-mode guards, and `50` Everystate TLA+ models / `233` configs). Published Windows and Linux prereleases remain on their live tags until `windows-0.11.4` / `linux-0.11.4` publish, and Aztec, PQAI, SEAL, Tacit, and Zama mainnet locks remain active.

**[Mac 0.11.2 Stable + Beta](https://github.com/regents-ai/cloak/releases) · Synchronized Stable + Beta feed (2026-12-15).** Synchronized `origin/main` == `origin/beta` release integrating 12 verified Cycle 5 lanes (Darkbloom 10x Console, Bio/Molecule/marimo, Arkhai SCM 3B/4A/4B + dedicated Arkhai Wallet, Pearl B9–B11, NEAR E2EE v4, Yukon Phase 2–3, POIDH 10x, IMD PR4/5, Cloud `/break-ui`, and dev-gated Tacit/PQAI, Zama v1, SEAL Phase 3 excluded from production builds) plus DeepSeek-V4.1-Flash-1214 (64 GB+), official logos, `P0-1`–`P0-5` security hardening, full-app `0.11.2` Screen QA fixes (`1d09304f2`), and `50` Everystate TLA+ models (`233` configs). Published Windows and Linux prereleases remain `windows-0.11.1` / `linux-0.11.1` until their next cut.

**[Mac 0.11.1 Stable](https://github.com/regents-ai/cloak/releases/latest) · Stable feed + Homebrew (2026-12-14).** Signed, Apple-notarized, and verified on `origin/main` with Sparkle EdDSA binary deltas from `0.10.10 (919)`, `0.10.8 (774)`, and `0.11.0 (1188)` plus automatic Homebrew tap promotion. Ships all 17 Section 3 waves alongside the full Tier A/B security & truthfulness sweep, Stable Audit Areas #1–#9, Cloud Audit `B1`–`B8`/`B12`/`M1`–`M8`, and §3 wallet/parser/credential hardening. Published Beta prereleases are live at **[Windows (`windows-0.11.1`)](https://github.com/regents-ai/cloak/releases/tag/windows-0.11.1)** (Setup + MSI, signed for in-app updates via `windows/beta-update.json`) and **[Linux (`linux-0.11.1`)](https://github.com/regents-ai/cloak/releases/tag/linux-0.11.1)** (x64/arm64 DEB/RPM + x64 AppImage).

**[Mac 0.11.0 Beta (985)](https://github.com/regents-ai/cloak/releases/tag/0.11.0-985) · Beta feed only (2026-12-13).** Signed, Apple-notarized, and verified on `09cc6b75` with a 15 MB binary delta from build 919 and 5 notarized runtime packs. GitHub Latest and Stable remain on [0.10.10 (919)](https://github.com/regents-ai/cloak/releases/tag/0.10.10-919); Homebrew stays at 774.

**[Windows (`windows-0.11.0-beta.1`)](https://github.com/regents-ai/cloak/releases/tag/windows-0.11.0-beta.1) and [Linux (`linux-0.11.0-beta.1`)](https://github.com/regents-ai/cloak/releases/tag/linux-0.11.0-beta.1) · Beta (2026-12-13).** Built and verified on `09cc6b75` (`Windows CI` `49097517024`, `Windows Hyper-V` `49097519003` 8/8, `Linux CI` `49097521035`, `Linux Release Bundles` `49097523421` 2/2). Windows installers are signed for in-app updates via `windows/beta-update.json`.

**[Mac 0.10.10 (919)](https://github.com/regents-ai/cloak/releases/tag/0.10.10-919) · Stable (2026-12-12).** The Stable offer uses the exact build first released on Beta on 12 December 2026 before the Beta feed advanced to [0.11.0 Beta (985)](https://github.com/regents-ai/cloak/releases/tag/0.11.0-985) on 13 December 2026. Both the app and disk image passed Developer ID and notarization checks. Signed updates from 878, 774 and 743 reconstructed the same files as the full download. [Update from build 774](#updating-cloak-on-macos) without changing channels. The Homebrew tap stays at 774. Windows and Linux live prereleases are on `windows-0.11.0-beta.1` and `linux-0.11.0-beta.1`.

**[Mac 0.10.9 Beta (878)](https://github.com/regents-ai/cloak/releases/tag/0.10.9-878) · 12 December 2026.** This signed and notarized build introduced the separate Beta feed. At launch, users on 0.10.8 or earlier had to install it manually to join Beta.

> **Previous Stable release · 0.10.8 (774) · 11 December 2026**
> Build 774 shipped **signed, Apple-notarized, and stapled slim `.dmg` builds (~109 MB)** on [GitHub Releases](https://github.com/regents-ai/cloak/releases/tag/0.10.8-774), EdDSA-signed Sparkle 2 (`2.8.1`) `appcast.xml` with LZMA binary deltas, automatic `regents-ai/homebrew-tap` cask updates, and **5 SHA-256-pinned on-demand runtime packs** (`vmlx` ~22 MB, `linux_vm` ~134 MB, Apple-notarized `anon_funds_ppv2` ~91 MB, Apple-notarized `anon_funds_zcash` ~6 MB, and Apple-notarized `orbio_incognito` ~44 MB, with `scripts/verify_prod_exclusion.py` enforcing `0` dev/JS/Node/ZK artifacts in `Cloak.app`).
> - **Quality & safety gates active on `main`:** `scripts/check_budgets.py` (reads live split prod LOC ceilings directly from source; `total_loc` uncapped — tests, `formal/`, `app/Sources/RegentsCloak/Dev/`, and Rust `#[cfg(test)]` excluded from prod), `scripts/bench_memory.py --smoke` (`13/13 [OK]`, enforcing `2048 MiB` Sealed VM boot RAM / `512 MiB` idle balloon floor live-verified on Apple Silicon & Windows Hyper-V), `./formal/check.sh --require-prover` (**50 Everystate TLA+ models / 233 configs + 6 OpenShell Z3 checks + 21 Lean 4 `CloakPPv2` theorems**), `scripts/check_release_readiness.py` (enforcing `CHANGELOG.md`, `app/release-notes.md`, and repo docs/formal count freshness), and full downloaded-DMG post-release verification.
> - **Cross-platform track:** Shared Rust core + Tauri v2 desktop shells (`windows/`), Windows Hyper-V `amd64` guest (`windows-0.11.0-beta.1`), and Linux `.deb`/`.rpm`/`.AppImage` (`linux-0.11.0-beta.1`, `glibc <= 2.39`) follow macOS; Windows & Linux prereleases publish as `--prerelease --latest=false` (`windows-<ver>-beta.N`, `linux-<ver>-beta.N`) without displacing macOS `Latest`.
> - **Still pending:** Independent third-party security audit, live funded Sepolia/Base dry runs & physical USB Ledger/Trezor checks for Cloak Private Funds, and a future Rust FIPS 204 `ml-dsa` verifier crate for Windows/Linux releases (not SLH-DSA). See [CHANGELOG.md](../CHANGELOG.md) for `v0.6.x–v0.10.10` release notes; the sections below preserve the original November 2026 Stage 1–3 release skeleton and early preview evidence.

## Mandatory Release Gates: Changelog & Changelog-Driven Docs Audit (All Platforms)

Every **macOS**, **Windows**, and **Linux** release MUST complete both steps before tagging/publishing (enforced automatically by `scripts/check_release_readiness.py` inside `app/release.sh`, `.github/workflows/linux-release.yml`, and `.github/workflows/windows-hyperv-boot.yml`):

1. **Update Both Changelogs (Zero Skipped Versions):**
   - Add a complete `## v<VERSION> (<CHANNEL>) — YYYY-MM-DD` section to `cloak/CHANGELOG.md` covering every major feature, behavior change, security hardening, and fix shipped since the previous release.
   - Add a matching entry to `regents` `platform/priv/public/changelog.json` (`/changelog/cloak`) — never skipping intermediate versions and never dumping prior releases into a later release's fixes — and verify with `mix test test/regents_web/cloak_hardening_test.exs`.
2. **Audit Every Changelog Item Against All Docs & Update for the Valid Version:**
   - Run `python3 scripts/check_release_readiness.py --audit-checklist --regents-dir <path-to-regents>` to list every bullet in `CHANGELOG.md` for `<VERSION>`.
   - Check each bullet against BOTH repositories and update existing pages (or add helpful new sections/pages) wherever behavior, defaults, UI labels, runtime packs, formal counts, or safety guidance changed:
     - **`cloak` repo docs:** `README.md`, `AGENTS.md`, `CLAUDE.md`, `docs/dev-runbook.md`, `docs/release.md`, `docs/tech-stack.md`, `docs/wallet-security.md`, `docs/shielded-wallet-privacy-model.md`, `docs/zcash-wallet.md`, `formal/README.md`, `formal/STATUS.md`, `formal/TRUST.md`, `formal/CLAIMS.json`.
     - **`regents` `/docs/cloak` docs:** `platform/priv/public/docs/cloak/**/*.md` (all 38+ pages), `platform/lib/regents_web/public_documents.ex` (`@cloak_docs_release`), `platform/lib/regents_web/cloak.ex` (checksums & platform metadata), and `platform/test/regents_web/cloak_docs_v010_test.exs`.
   - Keep **4-state honesty (`spec A19`)** intact: only mark features as active/released for the exact version and OS where they shipped.

First written 17 November 2026 at Sean's request; revised the same day
after a review he passed on. The rule the review set, which this plan now
follows: **the post's protections first, public claims after.** Packaging
and first-run work are needed, and do not stand in for them. Progress
still lives in [plan.md](plan.md).

Sizes are no longer given for anything that depends on a service outside
our control.

## The target

Vitalik's protected Pi workflow of 16 October
([the post](../reference/vitalik-post-2026-10-16.md)), with none of its
protections weakened, usable by someone who has never used Tor, Linux or
zkAPI. The proof is one demonstration: on a fresh Mac, the agent does a
real research task with tool calls and follow-ups, meets a hostile page,
makes several model calls, and finishes, while Cloak shows that nothing
left by a route it does not allow.

## Where Cloak is, said plainly

| The post asks for | Cloak today | Still to show |
|---|---|---|
| Agent in a sandbox | Works on one Mac: a guest with no network device | Escape attempts by a hostile agent |
| Tor for everything | Works for the daemon, the agent and its tools | Every process, DNS and helper, tried on purpose |
| A circuit per conversation | Built: each conversation has its own Tor identity | A check that two conversations never share one |
| Local rewording | Works; a failure sends nothing | The comparison with the reference on meaning and on what leaks |
| Payment that does not link chats | **Missing.** One wallet pays for every chat | All of it |
| Cover traffic | On: the guest runs the daemon's own cover, about three fetches a minute from a pool of 58 well-known pages Sean approved | Checked and measured on the real route; the sites have not agreed to automated visits |
| Easy install | Built from source by the chief | All of it |
| Review by someone else | None | All of it |

The model is the 9B one (`small-lead-gguf-grammar`), not the 27B one
looked at earlier. The whole app's memory has never been measured
together.

## Three stages

1. **Technical preview.** A few invited people. Tests install, the model
   download, the interface, whether tasks are useful, and recovery. The
   payment is wallet-linked and says so. No claim about privacy. On the
   public site only as a listed page at regents.sh/cloak, its text
   approved by Sean (19 November).
2. **Reference parity.** Private payment and cover traffic work, the
   gates below pass, and someone outside has reviewed it. This is the
   announcement.
3. **Broad launch.** People with no technical background install, fund,
   use, pause, update and recover it with no help. May come with stage 2;
   not assumed to.

## Who owns what (to be settled before payment goes into the guest)

Two daemons will run side by side: the post's, which rewords, and the
mainnet one, which pays. For each of these, one owner, written down and
checked: rewording; the conversation's Tor identity; leave to spend;
the provider's temporary key; the request that leaves. The risk is not
two daemons. It is a path between them that skips rewording or Tor.

**Settled 19 November (the chief's design; nothing built yet).** The Mac
keeps rewording and the conversation's Tor identity, as today. The
guest's sender is replaced by `cloak-pay`: the mainnet daemon with one
overlay file, as a guest user of its own, starting its companion as
upstream does. The post's daemon stays for cover traffic and the startup
check, and takes no part in a request.

| Item | One owner | Never holds | The check |
|---|---|---|---|
| Rewording | The Mac app (`Rewrite.swift` and the worker), called by Chat and the door | — | A stopped rewording sends nothing to `cloak-pay` |
| The conversation's Tor identity | The Mac app, passed with each request | — | The stand-in tor sees two conversations under two identities, and no payment traffic under either |
| Leave to spend | The Mac app: one queue; a deposit or withdrawal only on the owner's press | The provider's key | The agent, from its sandbox, gets no request served by any guest port |
| The provider's temporary key | `cloak-pay`, in memory only, a new key for every request | Text as written | Two requests carry two keys; none reaches the Mac |
| The request that leaves | `cloak-pay`, through the guest's tor port | — | The escape checks, and the identity check above |

Three things the mainnet daemon does not do, which the overlay and one
patch must: it answers any program on the guest's loopback with no pass
(so `cloak-pay` listens to the host only, over vsock); it sends every
stream, payment and chat alike, with no Tor identity (so the post's
identity code is carried over, the conversation's identity on the
request only and a fresh one for each payment connection); and a request
made while an earlier one settles can fail (so the Mac gives a turn only
when nothing is pending, and waits).

Kept safely, spelled out: the payment files live in one image file on
the Mac, attached to the guest as its only disk and opened there under a
key from the keychain, so they are encrypted at rest and written before
a request leaves, as upstream already journals. The signing key and the
note secret are in the guest, as the `cloak-pay` user; the agent's
sandbox cannot reach them, and what bounds a break of the guest is the
size of the deposit. The guest then has a disk, and the escape checks
are restated for it. Shapes not taken: the post's daemon in front of the
mainnet one (a new hop between two daemons, and text as written inside
the guest), and both programs on the Mac (untrusted code on the Mac with
a network).

Build order, each step ending in a running check, with stand-ins until
step 7: the overlay's front over vsock; the identity patch; holding
during settlement; the encrypted disk; the real companion and proving
keys with no network; the Mac side (a payer in place of the Tempo parts,
a new wallet sheet); the real service with no money; the first deposit
(Sean's own decision); the cutover, which moves the Tempo path under
its own mode, gives V the payer alone, and removes the Development bar
(decision 24 in [plan.md](plan.md); until 20 November the cutover was
to delete the sender, its host half and the Tempo wallet parts).

Sean's answers, 19 November:

- Send Original stays: a button "Send Original Text" in the message
  review area, and a checkbox "Never reword text. Reduces your privacy."
  With the box ticked Cloak departs from the post's "all prompts are
  locally rewritten", and says so. Read as Chat's own: what other apps
  and agents send through the door is always reworded.
- A deposit is the size the owner chooses, with a warning above $50 and
  a notice that mainnet fees for a deposit and a withdrawal come to
  about $3.50.
- Everyone may fund, but not while a deposit can be taken: "These
  contracts should never expire and take people's deposits, ever." The
  live vault's 30-day `claimExpired` and its pause are Open Anonymity's,
  in their contract. He also wants an address or ENS name, optionally
  given with the deposit, that may withdraw it. Neither can be had by
  changing Cloak; the way to them (ask upstream, or a vault and operator
  of Regents' own) is his open decision.
- The trial address's remainder stays where it is.
- Open: whether Chat's message goes ahead of a running task's requests.

Later the same day he settled these:

- The contract: "ok nvm, use zkAPI as normal. forget what I said. but the
  protocol should never take customer deposits, it shoul remain claimable
  / withdrawable by them". So Cloak uses the live vault and operator as
  they are, and no vault or operator of Regents' own is planned. The
  30-day `claimExpired` is still in that vault, so his wish is not met by
  it: until upstream changes it, Cloak's part is to show the day a
  deposit can be taken, to warn well ahead of it, and to keep Withdraw one
  press away (build step 6). Asking upstream to remove the expiry is a
  post under his name and waits for his own decision. The recovery
  address or ENS name is dropped with "forget what I said".
- The owner's Chat message goes ahead of a running task's requests in the
  one payment queue.
- No Anthropic-shaped address for now; again after private payment works.
- The Agents window shows what local apps send: each request's sender,
  model, stage and time. First built without any text; then, asked,
  he chose that a request opens to show what the app wrote and what
  Cloak sent instead, in memory only and gone when Cloak quits.
- Switches (his answers "1. a 2. a 3. a" and after): Cover traffic
  now; a Tor switch and a choice between zkAPI and the owner's own
  provider key after private payment and NEAR are in the app; Review,
  Saved chats and NEAR's proof freshness in Settings; and Cover, Tor and
  zkAPI shown on or off as pills under Chat's message box.
- NEAR's requests use the owner's own NEAR key, kept in the keychain;
  later each person brings their own. A key shared by all, run by
  Regents, is not planned.
- NEAR's enclave models are built now as a second, named mode, not after
  zkAPI is in the guest (decision 14 in [plan.md](plan.md)).

Sean's answers, 20 November:

- NEAR mode need not use Tor: "the Near mode of the app may or may not
  allow Tor to be used with it. it can be optionable only if it works,
  even if it is very slow". Tor is a switch inside NEAR mode, off until
  turned on; off, NEAR and Intel see the Mac's internet address.
- The list of NEAR server software Cloak accepts stays inside the app
  (`reference/near-pins.json`). When NEAR changes its servers, NEAR mode
  stops with the proof refused until the change is read and a Cloak
  update ships. To be counted over the next days and brought back if it
  is frequent; a list Regent signs and publishes, or accepting what NEAR
  itself signs, were the choices not taken.

- The modes are named Anon, NEAR Private AI and Local Llama, with a
  Modes button saying where each comes from (decision 19 in
  [plan.md](plan.md)).
- Settings ends with Feedback and Help: "add an 'Feedback and Help'
  section to the bottom of settings , which directs them to go to
  https://patchbay.help/regents.sh , and also provide a copy pastable
  string of text that tells an agent to post there".
- The Tor and zkAPI pills: "they should be animated buttons that react
  to clicks", and "a 1 second onhover should show a tooltip describing
  what that button controls". All three pills are buttons and say what
  they control after a second. Tor off in an Anon chat and zkAPI on are
  not built, so a press on either says so. Asked whether Anon chats get
  a Tor off switch now, he answered "15. a": Tor stays on in Anon, and
  the switch is built with zkAPI payment, as he chose on 19 November.
- The Cloak page takes the app's names ("14. a"): Anon, NEAR Private AI
  and Local Llama in its list of modes, in its drawn window and in the
  film, and its last line points to patchbay.help/regents.sh. "NEAR AI
  Gateway", which the page had, is the name of NEAR's own product.
- zkAPI payment is wanted in the app now: "why isnt zkAPI payment added
  yet? if vitalik can do it, we should be able to". Step 3 of the build
  order above was started the same hour.

## Gates for stage 2

Each is a check that runs, not a statement.

| Gate | What must be shown |
|---|---|
| Network escape | Pi, its tools, child processes, DNS and helpers reach nothing outside the allowed route |
| Conversation separation | Two conversations share neither a Tor identity nor a payment credential |
| Rewording | It happens on the Mac; a failure never sends the original |
| Payment | What the provider sees does not tie a chat to the funding wallet, under a stated threat model |
| Wallet recovery | A crash, restart, update or interrupted withdrawal loses no funds and spends nothing twice |
| Cover traffic | Real background requests go out by the required route, with measured timing and volume |
| Host and guest | A hostile agent cannot read wallet secrets, change the rewording rules, change the supervisor or read the Mac's files |
| Usefulness | Real tasks finish, not only probes |

## The work, in order

### P0

**1. Known faults** (was item 6). Under way. A deposit stuck opening,
the Funds sheet that spins, the message that comes back with its picks
as text. Each with a check that failed before. No acceptable build risks
money it could keep.

**2. zkAPI, whole, outside Cloak** (was item 3, first half). The exact
mainnet daemon, companion, keys and settings, in a container on this Mac
with Tor as its only way out: a small deposit, one paid request,
settlement, a withdrawal, and a restart in the middle of each. This
answers the open question first: whether Open Anonymity's service serves
a client that is not its own app. **Answered 17 November: it does.** A
$5 deposit, one paid request, its settlement, a restart and a full
withdrawal all passed, for about $3.57 in fees. Two more trips at $2
tried the edges: stops and crashes while a deposit was unmined, a request
unsettled and a withdrawal waiting all recovered, with nothing paid
twice. Two things for item 5 came out of them. A key for every request
means about 25 s a request and one at a time; a shared 60 s window is
fast and lets the provider link what shares it. And a request made while
an earlier one is still settling after a restart can fail instead of
waiting. Every deposit and transaction is Sean's own decision. If the service
refuses us, the item stops here and comes back to Sean; it is not
replaced by another way to pay.

**3. Cover traffic, the reference's own** (was item 4). Built 18
November, and on since 19 November. The guest's daemon runs the pinned
daemon's own cover (`zkapi-clientd/docs/COVER_TRAFFIC.md`): random
background HTTPS GETs through Tor, each worker on its own Tor identity,
no payment used. Its destinations, rate and concurrency live in one list,
`reference/cover.json`; an empty list would be cover off. The rate is
0.05 a second with 2 at once, inside the reference's ranges and below its
defaults of 5 a second and 4 at once; Sean kept it on 18 November. The
destinations are a pool of real, current, popular pages (Sean,
18 November), which may hold more than the sixteen the reference's
worker takes: at each start the guest picks sixteen of them at random and
gives those to the worker unchanged, until the next start, and the pages
themselves change over time. On 19 November Sean approved the pool: the
58 pages, on 32 sites, that answered a Tor visitor in one fetch each the
day before. Known limits: the sites have not agreed to automated visits;
the worker counts a page over 64 KiB as failed, and 48 of the 58 reached
that cap in the probe;
the same sixteen serve until the next start. Its checks against the
stand-in tor passed on 19 November and were then deleted (decision 15 in
[plan.md](plan.md)); nothing checks cover now. Still to do: a run on the real route, measured
against the policy. The goal,
corrected: **Cloak reproduces the reference's cover
traffic and claims nothing the reference does not.** Its own document says
it is background noise, not proven protection against traffic analysis,
and Cloak says the same.

**4. Escape and boundary checks.** The gates above for network escape,
conversation separation, and host and guest, written as checks that try
to break out. `tests/test_tor_path.py` covers the Tor port.
**19 November:** `tests/test_escape_path.py` now does, twelve attempts
in two guest boots, all passing; it found and closed one way for a
conversation to write its pass into another's folder. Not yet tried: the
guest's own sender and runner ports from inside the sandbox, payment
credentials (payment is not in the guest), and the Mac's files beyond
the guest having no disk or shared folder.

### P1

**5. zkAPI inside the guest** (item 3, second half). After 2 passes and
the ownership table is settled. The payment files kept on the Mac,
encrypted, written before a request leaves; the agent gets no way to
sign. "Kept safely" to be spelled out: encryption at rest, who may read
the keychain item, who may sign, how a half-written file is recovered,
backup. The Tempo wallet then stays as a mode of its own, and V pays
only through zkAPI (Sean, 20 November; decision 24 in [plan.md](plan.md)).
A second
decision for Sean before users: whether a service with a 30-day expiry
and an operator who can pause it is fit for people to leave money in.

**6. Outside review** (was item 9). Scope written now; reviewers sought
now. Choosing and paying them is Sean's.

**7. Install, model download, first run** (were items 1, 2 and 5).
- Signed with a Developer ID and notarized; opens with the Mac's normal
  first-run questions and no bypass steps. One bundle, an update path
  that checks a signature, keeps the wallet's files and refuses to start
  if a new part fails its check.
- Exact hashes, where each dependency came from, a signed manifest and a
  build others can repeat. Bit-for-bit sameness is a target, not a gate.
- Model download in the app, resumable, checked. A direct download shows
  the Mac's address to the model host: said at install, approved there,
  and never mixed up with the route prompts take.
- First run in steps, in plain words.

#### Updating Cloak on macOS

In **All modes**, choose **Cloak → Check for Updates…**. Check the offered version against your chosen channel, then choose **Install Update** and **Install and Relaunch**.

Build 774 checks Stable. From build 878 onward, choose **Beta** in **Settings → General → Update Channel** to receive future previews.

**Connection requirements.** App updates use direct HTTPS. **Local only** and **Anon only** pause checks and disable the channel picker. **Strict Offline Session** in Local Models is release-specific: on `0.10.x` Stable it did not block app updates in **All modes**, whereas `0.11.0` Beta (`Updates.swift:profileAllowsClearnetUpdates`) pauses clearnet update checks while Strict Offline Session is enforced. Turning Strict Offline Session off never enables updates in **Local only** or **Anon only**.

- **Remind Me Later** defers the offer. Cloak keeps any completed download.
- At **Ready to Install**, choose **Install and Relaunch** to restart Cloak
  now. To postpone the restart, leave Cloak open.
- If you see **Install on Quit**, the update is already queued. Choosing
  that button or closing the prompt leaves it set to install when you quit.
- **Skip This Version**, when shown, declines that version and cancels its
  scheduled installation.

**Skipped the update?** On build 1188, choose **Check Now**. On 878 and 919, switching channels does not reliably clear a skipped version. If the offer is still missing, use the signed disk image below.

**After relaunch**, compare the version in **Settings → General** with the release you selected. You can also check the installed build in Terminal.

```sh
plutil -extract CFBundleVersion raw -o - /Applications/Cloak.app/Contents/Info.plist
```

**Manual installation.** Download the disk image and `SHA256SUMS.txt` from the same [Mac release](https://github.com/regents-ai/cloak/releases) on a connected Mac. Transfer both files if needed. [Verify the image](../README.md#install) before opening it. Quit Cloak, copy it to Applications, then reopen it.

You can switch during a check. Cloak closes the old
offer and checks the new channel when the previous session ends. Keep Cloak
open until the new check finishes, especially if an update was queued for
quit. If the previous update is still closing, wait a moment and choose
**Check Now**. Switching back to **Stable** won’t undo an installation or
downgrade Cloak. You’ll get the next public build newer than yours.

#### Signing and release history

What Sean supplies and decides first:

1. An Apple Developer ID: the Developer ID Application certificate that
   signs the app and every part inside it, and the account that
   notarizes it. Sparkle also takes an update signed with the same
   Developer ID as the installed app, so a key can be changed; whoever
   holds the certificate can therefore make an update Cloak accepts, and
   it is guarded like the update key.
2. The update signing key: a pair made once with Sparkle's
   `generate_keys`. The public half goes into `update_key`. The private
   half signs every update, so where it lives is his choice: the
   keychain of the Mac that makes releases, an offline backup, or both.
   It never goes into the repository or within reach of an agent.
3. Where the feed and the downloads are hosted. The host sees each
   Mac's internet address at every check (at most once a day, and when
   someone presses Check for Updates…) and at every download, and
   nothing from a chat. Its address goes into `update_feed`, and must be
   HTTPS.

Maintainer signing notes, 18 November:

- Developer ID: yes. Its private key was made that day inside the login
  keychain of the release Mac (named "Regents Cloak Developer ID", RSA
  2048), and never written to a file. The CSR was uploaded to Apple and
  the certificate installed the same day under Team ID `367G3Z7G3J`,
  good until 18 December 2027, in the System keychain. Apple's public
  intermediate certificate (Developer ID Certification Authority, G2)
  was added to the login keychain, and the Mac then showed one valid
  signing identity. Once the Regent Labs, Inc. organization Apple
  Developer account is active, a new organization certificate will
  replace it. No backup of the key is kept by choice: it can be replaced
  at Apple. The notarization sign-in is saved as the keychain profile
  `cloak-notary`.
- The key: made that day with `generate_keys --account cloak`, in the
  login keychain of the release Mac. Its public half is
  `Dw2edhocMd1y+8c+Q5Lm0kG15miKI4TX+zj7tYuomjk=`. The private half is
  backed up in a password manager; the temporary file used for the copy
  was deleted.
- Stable uses `https://github.com/regents-ai/cloak/releases/latest/download/appcast.xml`.
- Beta uses `https://raw.githubusercontent.com/regents-ai/cloak/main/app/beta-appcast.xml` starting with Mac 0.10.9 (878).
- Both channels require Developer ID signatures, Apple notarization and stapled tickets for the app and the disk image. Sparkle signs updates with EdDSA. The optional ML-DSA-65 signature covers the checksum files. It is required only when `pq_release_public_key` is configured.

Maintainer release notes, 19 November (initial signed build):

- Signed and notarized with Team ID `367G3Z7G3J`.
- Sparkle updates are enabled in the signed build.
- Initial beta downloads were staged in `regents-ai/cloak-releases` and
  subsequently consolidated directly onto `regents-ai/cloak` GitHub
  Releases (`v0.2.0` onward).
- The page at `regents.sh/cloak` links directly to the signed releases
  and published checksums.

Then each release, by the chief alone, on this Mac:

1. Raise `release` in `app/release.json` (and `windows/src-tauri/tauri.conf.json` for synchronized desktop cuts), update `CHANGELOG.md` with the complete `## v<VERSION> (<CHANNEL>) — YYYY-MM-DD` section, audit and update all affected `cloak` docs (`README.md`, `AGENTS.md`, `CLAUDE.md`, `docs/*`, `formal/*`), write concise release notes in `app/release-notes.md` (1–3 plain-English bullets, ≤ 120 chars each and ≤ 360 chars total, no links or implementation jargon — enforced by `scripts/check_release_readiness.py` inside `app/release.sh`), verify `python3 scripts/check_release_readiness.py --platform macos --audit-checklist`, and commit.
2. For a Mac beta, run `app/release.sh --beta` from the clean commit reviewed and pushed to `beta`. Only the verified beta feed goes to `main`. This signs and notarizes the app and DMG, checks Gatekeeper and prepares a signed Sparkle update on the beta channel. Running without `--beta` prepares a Stable release and requires separate approval.
3. Run `app/publish.sh` from the same commit. A beta is a GitHub prerelease. Publication leaves Latest, the Stable feed and Homebrew unchanged. The script verifies the uploaded feed before copying it to `app/beta-appcast.xml`.
4. Download the tagged DMG. Compare its SHA-256 with the release, verify the Developer ID signature and stapled ticket on the disk image and enclosed app, then check both with Gatekeeper. Verify the beta entry, signed enclosure and versioned URLs before committing and pushing only the updated beta feed. Check that the public beta feed matches it and that Stable still points to the previous release.
5. Verify the [Mac update choices](#updating-cloak-on-macos) on a beta installation, including the next beta update and switching back to Stable. Keep public download links and the changelog accurate for each channel.

The drag-to-install window uses `app/install-window.tiff`, generated at
standard and Retina resolutions by `app/art.sh`. During packaging,
`app/install-window.py` points Finder at the copy on the mounted disk image
and positions the real Cloak app and Applications shortcut. Open the finished
disk image in Finder to check the artwork and both labels.

Releases so far:

- 0.5.0 (164), 19 November 2026, from commit `e19db9e`. Apple accepted
  the app and the image; Gatekeeper accepts the image as downloaded from
  `https://github.com/regents-ai/cloak-releases/releases/latest/download/Regents-Cloak.dmg`,
  and the feed's signature of it matches the update key in the app. On
  Sean's Mac the signed build starts and rewords (`cloak verify`). Not
  yet shown: a first run on a Mac that never had Cloak.
- 0.5.1 (168), 20 November 2026, from commit `9774db9`: Llama Normal
  chats and the modes' new names (decision 17 in [plan.md](plan.md)).
  Apple accepted the app and the image; the image downloaded from the
  address above is the one built, byte for byte, and Gatekeeper accepts
  it; the feed keeps 0.5.0's entry beside the new one, and its
  signature of the new image matches the update key in the app. The
  update itself, shown once on Sean's Mac: a copy of the published
  0.5.0, opened from a folder of its own, found 0.5.1 through Check for
  Updates…, installed it and reopened Paused as 0.5.1 (168), still
  notarized. Not yet shown: a first run on a Mac that never had Cloak,
  and an update found by the daily check rather than the menu.
- Seen in that update: Sparkle's window shows a blank icon, because the
  app has none, and no notes, because the feed carries none (the notes
  are on the release's page only). The icon came with 0.5.2.
- 0.5.2 (170), 20 November 2026, from commit `dba9a91`: the app's icon
  and the install window (decision 18 in [plan.md](plan.md)). Apple
  accepted the app and the image; the image downloaded from the address
  above is the one built, byte for byte, and Gatekeeper accepts it; the
  feed keeps the two earlier entries. Opened as a double-click opens
  it, on Sean's Mac: one window with the app's icon, the arrow and
  Applications, its labels readable in the dark appearance. Not yet
  shown: the same window on a Mac in the light appearance, and with
  Finder's tab bar off.
- 0.5.3 (172), 20 November 2026, from commit `7a1bc2f`: the app no
  longer ends by itself, the modes' new names and the Modes button
  (decision 19 in [plan.md](plan.md)), Feedback and Help in Settings,
  and pills that respond. Apple accepted the app and the image; the
  image downloaded from the address above is the one built, byte for
  byte, and Gatekeeper accepts it; the feed keeps the three earlier
  entries. On Sean's Mac, in the build before the release: Start, two
  minutes Running and Pause in one process; the Modes list and the
  Feedback and Help section pictured; help shown between 0.6 and 1.3 s
  of the pointer resting on Cover; a press on Tor showing its words;
  Cover off and on again. Not yet shown: the Modes list opening by
  itself under a resting pointer, VoiceOver on the new controls, and
  the update from 0.5.2 found by the app itself.
- 0.5.4 (179), 20 November 2026, from commit `9abe5b7`: a faint light
  under the pointer on what can be clicked, the sidebar marks' help,
  the Wallet sheet per kind of chat, a dash with its help for a balance
  or deposit not read, and price rows as in | out. Apple accepted the
  app and the image; the image downloaded from the address above is the
  one built, byte for byte, and Gatekeeper accepts it; the feed keeps
  the four earlier entries. On Sean's Mac, in the builds before the
  release: the light pictured on a chat row, a Settings row and Cover;
  the Wallet sheet pictured for three kinds of chat while Paused; the
  dash's help pictured ("Start Cloak to load the wallet balance.") and
  its value side read through accessibility as 264 points wide with
  that help; the model list read through accessibility while Running
  ("deepseek/deepseek-v4-flash-0731, $0.04 in, $0.21 out"). Not shown:
  the price rows' visible text, VoiceOver, and the app finding this
  update by itself.
- Seen on Sean's Mac only: macOS asked once whether to open the worker,
  as "(null)", because its sandbox folder there was made by ad hoc
  builds and the worker is now signed by a team. A Mac that only ever
  had released builds has no such folder and is not asked. Since
  20 November every build on Sean's Mac is signed with the same
  Developer ID (decision 16 in [plan.md](plan.md)), so it is not asked
  there again.

**8. Memory and speed, measured.** One table: the model and its
quantization; peak memory with the guest, tor, Pi, payment and the model
all active; cold and warm start; typical and worst rewording time; under
several tasks; after sleep and under memory pressure. 10 GB stays an aim
and is promised nowhere until this exists. The model is not swapped for
a smaller one to reach it.

**9. Many machines, many people.** At least ten installs on different
supported Macs, including a full disk, a broken download, sleep and
wake, and recovery. Three people is a smoke test only.

### P2

**10. Claims and the public home** (were items 7 and 8). A table of
every claim with the check behind it, published before any announcement.
Licence, history read before the repository opens, the page, the
announcement text: all Sean's.

## Standing limits

- No deposit and no movement of funds without Sean's own decision.
- zkAPI is not replaced by Boundless, plain API keys or any other
  payment in the public protected build to meet a date.
- No date is given for stage 2 until item 2 has passed.
- Written permission has been granted for the Darkbloom Earn window (`app/Sources/RegentsCloak/Darkbloom*.swift`), which is included in `app/build.sh` and `app/release.sh` by default.

## What could make this plan wrong

- Item 2 can fail for reasons that are not ours: the service calls
  itself unaudited, its keys come from one party, a deposit expires to
  the operator after 30 days, and the operator can pause it.
- Nobody but Sean has used Cloak.
- The whole app's memory is unmeasured.
