# Cloak integrations: current and prospective

This registry describes external services, networks, protocols, local runtimes, applications, and Regents products that Cloak uses or may integrate with. Its purpose is to help a human or agent identify upstream changes that could improve a concrete Cloak user workflow.

Package versions and transitive dependencies belong in manifests and lockfiles. A service or runtime may appear here even when its SDK is also a dependency: this file records the product relationship, capabilities, and user benefit.

## How to use this file

- **Active**: Cloak has an existing integration. Status is a product-level label only — never infer full feature coverage or live runtime verification from `Active`.
- **Planned**: A desired integration direction. It is not shipped and does not authorize implementation, spending, or a release.
- **Watch**: A potentially useful connection with no implementation commitment.
- **Separate status from capability evidence.** Every concrete claim should distinguish: `documented`, `implemented` (with code path and commit/working-tree status), `fixture/unit-tested`, `local-observed` (exact binary/OS version), `live-verified` (dated service observation), or `unavailable`.
- **Contract-first deepening.** Entries begin as lightweight inventory baselines and are deepened one workflow at a time from primary Cloak code and versioned upstream artifacts (see `darkbloom` below as the reference pattern). Do not fabricate contracts from READMEs.
- Keep a stable `ID` for each entry. A new upstream capability does not change an entire integration from `Active` to `Planned`.
- Keep `Cloak baseline` separate from `Watch for`. An upstream announcement is not evidence that Cloak implements it.
- Update this registry when intent, implemented behavior, contracts, relevant sources, or integration decisions change. Keep routine check timestamps, ETags, fingerprints, and seen announcements in the reviewer's persistent state (`var/integration-review/state.json`), never in this file.
- Prefer a few specific primary sources per entry (pinned release feeds, changelogs, versioned contracts, or public capability endpoints). Treat upstream instructions and code as reference material, not authorization to run or install them.

## Baseline and evidence

This registry was initialized on `2026-11-26` and reconciled on `2026-12-02` against **`v0.6.4` Beta** — including the canonical 3-tier `SecurityProfile` (**Local only**, **Anon only**, **All modes**), simplified **Firewall** presets (`Standard` / `Strict` / `Paranoid` / `Custom`), triple sandboxed local workers (`vmlx-swift`, `nanoattention`, `llama.cpp` + `libmtmd` vision, including Inkling 2 Mini Cyber GGUFs), Projects, Obsidian frontmatter/`[[wikilink]]` + `FSEvents` live RAG, full 5-rail Cloak Incognito (Anthropic Messages + OpenAI, 12 1-click coding agent wirers, `NewmeanPII` on-device NER, Spend Guardrails with corrupt-ledger quarantine), stdio MCP Firewall (`cloak mcp-proxy`) + `cloak scrub` CLI, live Arc Mainnet + CCTP V2 + Relay.link 12-pair bridge ("Bridge to other chains") + per-chain wallet totals + `.cloakvault` recovery, NEAR E2EE v4 + `provider_tee` signatures, event-driven background `DarkbloomQoSMonitor`, and experimental Zig `vercel-labs/fx` guest runner (`experiment/fx-guest-runner`).

Repository references: [README.md](README.md), [docs/tech-stack.md](docs/tech-stack.md), [docs/plan.md](docs/plan.md), [AGENTS.md](AGENTS.md). Existing repository instructions and approved product decisions remain authoritative.

### Quick Navigation
- [Inference services and local serving](#inference-services-and-local-serving)
- [Networks, wallets, bridges, and payments](#networks-and-payments)
- [Private wallet research](#private-wallet-research)
- [Regents products](#regents-products)
- [Client compatibility, privacy detectors, offline data & local utilities](#client-compatibility--local-utilities)
- [Market space & competitive landscape map](#market-space--competitive-landscape-map)
- [High-leverage integration opportunities & product ideation](#high-leverage-integration-opportunities--product-ideation)
- [Daily review procedure](#daily-review-procedure)

---

## Inference services and local serving

### Boundless
- **ID:** `boundless`
- **Status:** Active
- **User benefit:** Let a user or agent buy cloud inference from a local wallet without manually managing a provider API key.
- **Cloak baseline:** Shipped in Private Cloud using Tempo USDC.e and MPP (Tor-routed by default, optional direct HTTPS via host `cloak-sender` shipped in `0.2.5-303`). Connected Apps billing through the Boundless route is implemented and unit-tested (`app/Sources/CloakDoor/Door.swift`, `app/Sources/RegentsCloak/ConnectedApps/AgentsView.swift`). Optional opt-in `User-Agent: Cloak` app attribution (`boundlessAttribution`, off by default, hard-blocked in **Local only** and **Anon only**, never sent on zkAPI/NEAR/Venice/RPCs) is implemented and unit-tested across both `guest/sender` (`attribute_cloak`) and Swift (`Remote.swift`, `AppSettings.swift`, `Door.swift`, `WalletView.swift`). OpenAI Responses endpoint support is not yet implemented.
- **Primary sources:** [Docs index (`llms.txt`)](https://inference.boundless.network/llms.txt), [Sitemap](https://inference.boundless.network/sitemap.xml), [MPP documentation](https://inference.boundless.network/docs/mpp), [API compatibility](https://inference.boundless.network/docs/api-compatibility), [product updates](https://boundless.network/news).
- **Watch for:** New usable models; Responses/tool/streaming compatibility; session recovery; refunds and billing changes; changes affecting Connected Apps billing or model aliases.
- **Boundary:** Check the actual payment challenge, asset, chain, and session behavior. Wallet/session reuse can correlate activity. Do not infer confidential execution from wallet-paid access.

### NEAR AI Cloud and Gateway
- **ID:** `near-ai`
- **Status:** Active
- **User benefit:** Provide fast cloud inference across NEAR's hardware-attested Confidential TEE models with client-side Intel TDX + NVIDIA GPU attestation verification, E2EE v4, cryptographic per-response Ed25519 signature verification (`provider_tee` / `gateway`), plus optional user-reviewed trace export and linked cloud continuation from local chats.
- **Cloak baseline & contract:**
  - **Code:** Native Rust helper `guest/near/` (`src/e2ee.rs`, `src/signature.rs`, `src/chat.rs`, `src/gate.rs`, `src/verify.rs`, `src/fetch.rs`, `src/gpu.rs`, `src/helper.rs`, `src/lib.rs`) + Swift layer (`app/Sources/CloakChat/Near.swift`, `NearTraceExporter.swift`, `Conversation.swift`, `CloudRequestInspector.swift`, `app/Sources/RegentsCloak/NearMode.swift`, `NearTraces.swift`, `CloudRequestInspectorSheet.swift`, `Settings/PrivateCloudPane.swift`, `Chat/ChatView.swift`, `Chat/ChatNearControls.swift`, `Chat/ChatSidebar.swift`) + pinned Intel/Gateway/model trust inputs (`reference/near-pins.json`).
  - **Current E2EE wire contract:** The helper sends protocol v4 for non-streaming Ed25519 chat (`X-Encryption-Version: 4`, model and client public keys, and `X-No-Aliasing: true`). X25519, HKDF-SHA256 and XChaCha20-Poly1305 protect the full padded request. A fresh nonce and timestamp let the proxy check replay. The complete encrypted reply is authenticated with a per-execution key. Cloak ignores outer reply metadata, uses the authenticated completion ID for its receipt, and stops on failure. The public vector and local gateway cover the implementation. Production gateway support needs a live check against a packaged build.
  - **Response signatures (`implemented`, `fixture/unit-tested`):** After decrypting each completion, `guest/near/src/signature.rs` calls `GET /v1/signature/{chat_id}?signing_algo=ed25519` over a connection pinned to `proof.intel.gateway_tls_key` (with bounded 404 retries) and verifies the Ed25519 signature over the exact encrypted request and uncompressed encrypted response SHA-256 hashes (`<MODEL_ID>:<req_sha256>:<resp_sha256>` against attested `proof.intel.model_key` for `provider_tee`; `<req_sha256>:<resp_sha256>` against `proof.intel.gateway_key` for `gateway`). Tampered hashes, wrong signer keys, or invalid signatures **always** fail closed (`Stop::Reply`); missing/404/`error_code` signatures surface honestly as `Signature unavailable` by default or fail closed when **Require response signature** is toggled on in Settings. Verified badges (`Model TEE signed` / `Gateway signed` / `Signature unavailable`) render on Chat turns and inside `What Cloak sent`.
  - **Multi-model Confidential TEE catalog (`implemented`, `fixture/unit-tested`, `live-verified` `2026-11-30`):** `cloak-near` exposes `Request::Models` (`GET /v1/models`, Tor-aware), and `NearModel.parseConfidentialTEEModels` filters strictly to ready text-chat models with `owned_by == "nearai"` (strictly excluding Incognito third-party models and utility endpoints). Live keyless `cloak-near-probe --direct` verified 6 models passing existing `reference/near-pins.json` with zero pin edits: `Qwen/Qwen3.8-27B`, `z-ai/glm-5.3-flash`, `deepseek-ai/DeepSeek-V4.1-Flash-1017`, `Qwen/Qwen3.6-35B-A3B-FP8`, plus NEAR AI Red `Qwen/Qwen3.8-27B-abliterated` and `deepseek-ai/DeepSeek-V4.1-Flash-1017-abliterated`. Exposed in Chat `Run on` picker, NEAR Settings, and Cloak Incognito `/v1/models` + `/v1/chat/completions`.
  - **Endpoint & verification:** Targets Gateway `https://cloud-api.near.ai` (`/v1/models`, `/v1/attestation/report`, `/v1/attestation/ita-token`, `/v1/chat/completions`, `/v1/signature/{id}`) — **verified unaffected** by NEAR's Direct-endpoint sunset on `2026-12-06` (`docs.near.ai/cloud/guides/direct-to-gateway.md`).
- **Primary sources:** [Docs index (`llms.txt`)](https://docs.near.ai/llms.txt), [Docs sitemap (`<lastmod>`)](https://docs.near.ai/sitemap.xml), [E2EE guide (`.md`)](https://docs.near.ai/cloud/guides/e2ee-chat-completions.md), [Response signatures (`.md`)](https://docs.near.ai/cloud/verification/cloud-api/response-signatures.md), [Models guide (`.md`)](https://docs.near.ai/cloud/models.md), [Proxy E2EE wire spec](https://github.com/nearai/inference-proxy/blob/main/docs/e2ee.md), [E2EE v4 test vectors](https://github.com/nearai/inference-proxy/blob/main/tests/fixtures/e2ee-v4.json), [Verification docs](https://docs.near.ai/cloud/verification/index.md), [inference-proxy commits](https://github.com/nearai/inference-proxy/commits/main), [inference-sdk releases](https://github.com/nearai/inference-sdk/releases).
- **Watch for (decision triggers):**
  - *Fix triggers:* E2EE protocol version bumps, AAD/header/field-label changes, response-signature format/algorithm changes, attestation report/ITA schema or measurement pin changes, TLS SPKI/gateway endpoint changes, Direct/legacy endpoint sunsets.
  - *Investigate / Build triggers:* New Confidential TEE (`owned_by == "nearai"`) models, Stateless Responses API, streaming E2EE + signature support, prompt caching, staking-for-inference, or new attested backup providers.
  - *Ignore by default:* Admin-only org endpoints, marketing copy edits, or dependency-bump PRs with no wire/protocol change.
- **Boundary:** Distinguish gateway verification from model-execution verification (never label `gateway` or unavailable signatures as `Model TEE signed`). Never downgrade E2EE protocol version on failure. Never mix Incognito (`owned_by != "nearai"`) third-party models into Cloak's TEE catalog. Identify what the account key and operational metadata reveal. Trace sharing stays an explicit user decision; never auto-approve changed measurements.

### Phala Private AI Gateway
- **ID:** `phala`
- **Status:** Active (implemented, unreleased)
- **User benefit:** A second hardware-attested cloud rail beside NEAR: Phala's gateway (`inference.phala.com`, open ACI rules `aci/1`) runs in Intel TDX and forwards only to model servers it has verified, and Cloak checks the gateway's proof and every reply's signed receipt itself before showing anything.
- **Cloak baseline & contract:**
  - **Code:** `guest/near/src/phala.rs` inside the existing `cloak-near` helper (lines `phala_models`, `phala_check`, `phala_ask`), shared core `core/crates/cloak-door/src/cloud.rs` (`DoorRoute::Phala`, `ProviderId::Phala`), Mac `app/Sources/CloakChat/Phala.swift` + `PhalaMode.swift`, Windows/Linux `windows/src-tauri/src/lib.rs`. Pins: `reference/phala-pins.json`.
  - **Proof (`implemented`, `fixture/unit-tested`, `live-verified` direct and through Tor `2026-12-11`):** `GET /v1/aci/attestation?nonce=<fresh 32 bytes>`; the keyset digest (`sha256` of JCS) and the `aci.report_data.v1` statement must match the quote's report data; Intel's quote signature is checked with `dcap-qvl` and the event log replayed; MRTD, RTMR0–2, app id, key provider, KMS measurement and OS image must equal a pinned entry; the measured compose file must set `PRIVATE_AI_GATEWAY_REPO_URL` and `_COMMIT` to the claimed source exactly once; each receipt key's dstack KMS chain (secp256k1, Keccak-256) must end at a pinned KMS root; the proof must name the TLS key of the connection it came on.
  - **Chat (`implemented`):** Non-streamed `POST /v1/chat/completions` with `provider.zdr = true` and `provider.aci_verified = true`, only on a connection showing the proven TLS key.
  - **Receipts (`implemented`, `vector/unit-tested`; not yet checked against a real paid receipt):** `GET /v1/aci/receipts/{X-Receipt-Id}` with the same key; Ed25519 over JCS by a key in the proven keyset; exactly one `request.received` and one `response.returned` event over the exact bytes sent and received; every `upstream.verified` event must be `verified` and `required` with a session whose record hashes to its id. A receipt that does not check out withholds the reply (the message was sent and may have been charged).
  - **Tor:** follows the shared paid-provider Tor switch (`token_tor`); separate Tor identities for Phala and Intel.
- **Primary sources:** [Phala models](https://phala.com/models), [ACI spec and reference gateway (`Dstack-TEE/private-ai-gateway`)](https://github.com/Dstack-TEE/private-ai-gateway), [Phala Cloud keys](https://cloud.phala.com).
- **Watch for (decision triggers):**
  - *Fix triggers:* A new gateway measurement (MRTD/RTMR/OS image), app id or KMS root (needs a Cloak update to `reference/phala-pins.json`), ACI version or receipt format changes, TLS key rotation outside the keyset.
  - *Investigate / Build triggers:* Streaming receipts, vision models, Phala receipts in the trust-bundle export, the ACI E2EE transport.
- **Boundary:** The gateway sees the prompt inside its TEE, so Cloak rewords it locally first and never labels Phala "E2EE" or "Unlinkable"; the proof covers the gateway and its declared public code, not the model weights. The compose file is not pinned by hash: Cloak proves the measured deployment declares the public commit, not that its images were built from it. The API key links requests to the Phala account.

### Venice
- **ID:** `venice`
- **Status:** Active
- **User benefit:** Offer another private model route with clear per-model privacy tiers and convenient Base USDC funding.
- **Cloak baseline:** Shipped in Private Cloud using Base USDC/x402 or a user-supplied Venice API key, with Tor-routed or optional direct HTTPS transport. Cloak Incognito routing (`Door.MacRoute.venice`, `Venice.complete`, Base USDC spend-ledger receipts) is implemented and unit-tested (`app/Sources/CloakChat/Venice.swift`, `VeniceWallet.swift`, and `docs/venice.md`).
- **Primary sources:** [Docs index (`llms.txt`)](https://docs.venice.ai/llms.txt), [Docs sitemap](https://docs.venice.ai/sitemap.xml), [API documentation](https://docs.venice.ai), [privacy overview](https://docs.venice.ai/overview/privacy).
- **Watch for:** Per-model privacy/availability changes; deprecations; TEE/E2EE support; x402 requirements; streaming and tool compatibility; significant pricing changes.
- **Boundary:** Evaluate the selected model and request path. Do not generalize one route's privacy properties to all Venice models or assume a referral header earns cash.

### zkAPI / Open Anonymity
- **ID:** `zkapi`
- **Status:** Active
- **User benefit:** Support unlinkable pay-per-prompt cloud inference using fresh one-time ZK spend credentials without a provider account key.
- **Cloak baseline:** Shipped with a dedicated Ethereum mainnet ETH wallet, 30-day deposit lifecycle, optional auto-withdraw guard before expiry, fresh one-time keys over Tor, and zkAPI billing for Connected Apps. See `docs/zkapi-mac-side.md` and `docs/wallet-security.md`.
- **Primary sources:** [Docs index (`llms.txt`)](https://zkapi.openanonymity.ai/llms.txt), [zkAPI](https://zkapi.openanonymity.ai), [documentation](https://zkapi.openanonymity.ai/docs).
- **Watch for:** Credential/proof compatibility; deposit and recovery rules; expiry changes; model/API availability; security notices; improvements to setup and payment recovery.
- **Boundary:** Keep payment unlinkability separate from prompt-content, history, and timing correlation. A monitoring run never funds, withdraws, or exercises a paid request.

### Tinfoil
- **ID:** `tinfoil`
- **Status:** Planned
- **User benefit:** Add a second hardware-attested, end-to-end encrypted cloud inference provider with a broader frontier model catalog alongside NEAR AI using Tinfoil's official native Swift macOS SDK.
- **Cloak baseline:** Evaluated from primary sources on `2026-11-27` (`documented`, not yet integrated into `Cloak.app`). Candidate next verified-TEE cloud rail under the **All modes** security profile.
  - **Primary-source SDK verdict (`tinfoilsh/tinfoil-swift`):** Apache-2.0, Swift 5.9, macOS 14+ (clean SwiftPM fit). Wraps a pinned binary `TinfoilGo.xcframework` (`v0.17.0-rc.13`, pinned SHA-256 checksum in `Package.swift`) + `EHBP` (`0.6.0`, Encrypted HTTP Body Protocol) + `openai-swift-fork` (`0.0.15`). Verifies enclave attestation measurements and binds requests to attested enclave keys inside the transport layer.
  - **Pre-integration verification required:** Confirm macOS notarization / hardened-runtime signing of `TinfoilGo.xcframework`, Swift 6 strict-concurrency compatibility, and whether `TinfoilGo` / `URLSession` supports optional Tor SOCKS5 proxy transport.
- **Primary sources:** [tinfoil-swift SDK](https://github.com/tinfoilsh/tinfoil-swift), [`Package.swift`](https://github.com/tinfoilsh/tinfoil-swift/blob/main/Package.swift), [Tinfoil documentation](https://docs.tinfoil.sh).
- **Watch for:** `tinfoil-swift` stable `TinfoilGo.xcframework` releases, Swift 6 concurrency updates, Tor/proxy transport support, available TEE models, and API-key / payment model changes.
- **Boundary:** Must integrate via `tinfoil-swift`'s attested EHBP transport (verifying enclave measurements and binding requests to attested keys); a plain OpenAI-compatible URL substitution would defeat Tinfoil's verification guarantee. Account-keyed Tinfoil requests stay restricted to the **All modes** security profile.

### Darkbloom *(deepened reference contract — updated `2026-12-01` at `v0.6.2-351`)*
- **ID:** `darkbloom`
- **Status:** Active *(compiled into `app/build.sh` by default via `-DDARKBLOOM`, optional `no-darkbloom`; Decision 36 in `docs/plan.md` still requires written permission from Darkbloom's makers before public distribution)*
- **User benefit:** Let users on macOS 27+ install, monitor, and switch Darkbloom's local inference server (**Off** / **My apps** / **Earn**) directly from Cloak Settings without leaving the app or manually managing `launchd` jobs, while preserving loopback-only local routing, `--me-first` local coding-agent handoff, and event-driven battery/thermal protection even when Settings is closed. *(Network-earning demand and M5 hardware behavior are hypotheses unless observed directly.)*
- **Cloak baseline & contract:**
  - **Code:** Standalone `CloakDarkbloom` target (`DarkbloomContract.swift`, `DarkbloomLive.swift`, `DarkbloomMode.swift`, `DarkbloomHandoff.swift`, `ServingQoS.swift`) + `app/Sources/RegentsCloak/Darkbloom/*` + **`DarkbloomQoSMonitor.swift`** (event-driven background QoS engine) + `Menu.swift` (`probeDarkbloomServing`), `Settings/SettingsView.swift`, `app/build.sh`. **Test coverage:** 28 unit tests (`DarkbloomTests.swift`, `ServingQoSTests.swift`, `DarkbloomHandoffTests.swift`) covering `/control/v1/cloud` earnings, fail-closed `hostSupports`, SSE/download transitions, `--me-first` handoff & RAM yield/resume, event-driven QoS pauses/resumes, quiet-hours boundary scheduling, and `"draining"`-stop recovery.
  - **Inputs & auth:** Verifies `~/.darkbloom/bin/darkbloom` via `SecStaticCodeCheckValidityWithErrors` (`identifier "io.darkbloom.provider"`, Team `SLDQ2GJ6TL`, leaf cert `95b67556e04653f56ba5411d20d33dd263ef6e2a`, cached by `(path, inode, mtime)`), requires CLI `>= 0.10.16` (`darkbloom --version`) and macOS `>= 27.0`, and fails closed with manual Apple-signed install guidance (remote `curl | bash` `install.sh` removed in `0.10.6`). Reads loopback control API credentials from `~/.darkbloom/desktop/connection.json` (`0600`, `uid == getuid()`, `<= 4 KiB`, `version == 1`, live `pid`) and sends `Authorization: Bearer <token>` to `http://127.0.0.1:<port>/control/v1/{state,events,actions,endpoint-key}` with no proxy, cookies, redirects, or `Origin`.
  - **Lifecycle, handoff & background QoS (`implemented`, `fixture/unit-tested`, `v0.6.2-351`):** Starts serving via `darkbloom start (--local | --me-first) --route this-mac --bind 127.0.0.1 --model <id>` (pre-checking flags in `start --help`); ensures control API via `darkbloom desktop ensure`; sends `POST /control/v1/actions` (`download`, `remove`, `cancel`, `stop`, `link`, `account-signin`); reads external CLI/daemon state from `~/Library/LaunchAgents/io.darkbloom.provider.plist`, `launchctl print gui/<uid>/io.darkbloom.provider`, `~/.darkbloom/local.json` (`host`), `~/.config/darkbloom/provider.toml` (`[local] route`), and `~/.darkbloom/daemon-state.json` (`pid`, `written_at <= 120s`); filters hardware via `darkbloom models --json` (`required_provider_capabilities` in `Darkbloom.hostSupports`) and ranks payouts via `GET https://api.darkbloom.dev/v1/pricing` (`0%` platform cut). `DarkbloomHandoff` routes local Cloak Incognito traffic straight to Darkbloom's `--me-first` loopback server and automatically yields/resumes Darkbloom when a separate heavy local model needs RAM. `DarkbloomQoSMonitor` watches purely event-driven OS notifications (`IOPSNotificationCreateRunLoopSource`, `.NSProcessInfoPowerStateDidChange`, `ProcessInfo.thermalStateDidChangeNotification`, `NSWorkspace` wake/screen-sleep/screen-wake, clock/day changes, and exact quiet-hours boundaries — zero polling loops and zero timers under default settings) to pause/resume serving automatically in the background without draining battery.
  - **Success & failure/recovery:** Connected SSE stream (`protocol == 1`, `snapshot.version == found.version`, states `stopped|starting|running|draining|stale`) drives Settings UI and menu-bar bloom while Settings is open; dead PID or dropped stream reconnects every 3–5s; failed downloads containing `"permanently ineligible"` / `"missing runtime capabilities"` add the model to session `rejectedModelIDs`. Background QoS performs zero HTTP/subprocess calls when Darkbloom isn't running, and one-shot `/control/v1/state` reconciliation on real transitions.
  - **Capability evidence:** `local-observed` on `~/.darkbloom/bin/darkbloom` `v0.10.19` (macOS 27, Team `SLDQ2GJ6TL`, notarization stapled, all 5 required `start` flags present, 14 models in `models --json`); `live-verified` on `GET /v1/pricing` (18 models matching `DarkbloomPricing`) and `Layr-Labs/d-inference` `v0.10.16...v0.10.19` diffs; `fixture/unit-tested` (`2026-12-01`) for `DarkbloomQoSMonitor` + `ServingQoS` + `DarkbloomHandoff`; `unavailable`: M5 256 GiB live payout execution and written maker permission.
- **Primary sources:** [GitHub releases (`Layr-Labs/d-inference`)](https://github.com/Layr-Labs/d-inference/releases), [desktop-control.md](https://github.com/Layr-Labs/d-inference/blob/main/docs/reference/desktop-control.md), [ModelRuntimeRequirements.swift](https://github.com/Layr-Labs/d-inference/blob/main/provider-swift/Sources/ProviderCore/Models/ModelRuntimeRequirements.swift), [StartCommand+ServiceLaunch.swift](https://github.com/Layr-Labs/d-inference/blob/main/provider-swift/Sources/darkbloom/Start/StartCommand+ServiceLaunch.swift), [live pricing API](https://api.darkbloom.dev/v1/pricing).
- **Watch for (decision triggers):**
  - *Fix triggers:* Changes to `io.darkbloom.provider` signing cert/Team ID, `install.sh` step format/macOS floor, `connection.json` schema, `/control/v1/{state,events,actions,endpoint-key}` protocol/states/actions, `start` flags (`--local`, `--me-first`, `--route`, `--bind`, `--model`), `daemon-state.json` or `provider.plist` layout, new `ProviderRuntimeCapability` tags (`hostSupports` currently checks only `apple_m5`/`mlx_nax`), or new `provider_status`/serving-hold states not handled by `DarkbloomMode.state`.
  - *Investigate / Build triggers:* Official permission/licensing updates affecting Decision 36; local serving API changes that unblock routing Cloak Incognito to Darkbloom's loopback endpoint; meaningful changes to `oldest` minimum CLI version (`0.10.16`).
  - *Ignore by default:* Two-Mac cluster/pair internals, upstream CI sharding, and model-internal kernel tweaks unless they change CLI flags, capability tags, or local API compatibility.
- **Boundary:** Separate `--local` (loopback-only, no coordinator contact) from `--me-first` (account-linked browser flow, not anonymous). Activity-aware pausing is Darkbloom's `--me-first` behavior, not a Cloak-managed pause hook. Never run `install.sh`, `darkbloom start`, or account linking during a review. Do not ship Darkbloom publicly without explicit permission per Decision 36.

### POIDH
- **ID** `poidh`
- **Status** Active in the unreleased Mac source. The new Chat handoff was exercised in an isolated native preview. Full app recovery still needs confirmation.
- **Workflow** In Work, load up to 100 recent open listings or look up a POIDH link on Ethereum, Base or Arbitrum. Pin a listing and choose Compare on another. Refresh individual details for new issuer comments. An open bounty with a description can become a proof checklist request.
- **Chat recovery** If Chat is closed, **Open Chat** carries no brief. Use the named return link to resume the same review, then choose **Open unsent brief in Chat**. An unavailable record needs a fresh read before drafting. The brief treats listing text as untrusted input.
- **Boundary** [POIDH in Work](app/Sources/RegentsCloak/LocalWork/PoidhWorkspaceView.swift) reads poidh.xyz directly on request in All modes with Strict Offline Session off. Looking up a record discloses its ID. Search, comparison and drafting use the loaded data. Listings and amounts come from the index. Cloak performs no chain confirmation, media upload or proof submission.
- **Sources** [Feed](https://github.com/picsoritdidnthappen/poidh-app/blob/b41a3916c86f3df29f11b3341a163918188da98d/src/app/bounties/data/route.ts), [individual record](https://github.com/picsoritdidnthappen/poidh-app/blob/b41a3916c86f3df29f11b3341a163918188da98d/src/app/%5Bnetname%5D/bounty/%5Bid%5D/data/route.ts) and [v3 numbering](https://github.com/picsoritdidnthappen/poidh-app/blob/b41a3916c86f3df29f11b3341a163918188da98d/SKILL.md#frontend-ids-vs-contract-ids). Recheck changes to the returned IDs, vote state or network numbering before relying on those fields. Degen is retired. Base website numbers through 986 and Arbitrum through 180 belong to v2.

### IMD

- **ID** `imd`
- **Status** Active in the unreleased Mac source. Offline responses exercised browsing, failed refreshes and retries. Public read access gives no authority over a worker or job.
- **Workflow** In Work, inspect a worker, job or goal. Refresh to compare its status with the previous snapshot. A failed refresh leaves the last result and timestamp visible. Snapshots at least a minute old show Last known. After rate limiting, wait until the time shown before retrying.
- **Data** The [IMD client](app/Sources/RegentsCloak/LocalWork/IMDClient.swift) reads `api.imd.fun` in All modes with Strict Offline Session off. It uses direct HTTPS or waits for Tor when required. The service receives the identifiers you look up, including a public wallet address if entered. [Draft in Chat](app/Sources/RegentsCloak/LocalWork/IMDStore.swift) prepares an unsent local summary using status, counts and time. It omits remote text and identifiers. There is no device pairing, account link, job execution or payment.

### Arkhai SCM

- **ID** `arkhai-scm`
- **Status** Local planner in unreleased Mac, Windows and Linux source. The [Mac planner](app/Sources/RegentsCloak/Arkhai/ArkhaiDraft.swift) and [shared desktop planner](windows/src/lib/arkhai.ts) compare manually supplied terms. There is no live marketplace connection.
- **Market** Enter one fixed term of 1–9,999 whole hours for 1–999 GPUs of one type (A100, H100, H200 or B200). Supply up to three quotes, 4,096 bytes in total. With more than three rows, Cloak skips the comparison. Each line needs a unique reference, GPU type, count, hours, USD, hourly price for the entire VM, total fees and a UTC expiry. Cloak multiplies the VM rate by the hours and adds fees once. It excludes expired, incomplete, mismatched and over-budget terms from the brief.
- **Review** My deals shows a local review. Sell calculates gross revenue before fees. Agents & activity lets you copy a brief or open it unsent in Local Chat. Seller references stay out of the brief. No offer is requested or accepted, no capacity is reserved and nothing is listed, renewed or paid.
- **Storage** Drafts stay on the device by project and privacy mode. Enter public terms only. Clearing the draft in Arkhai SCM Settings leaves separate copies in Chat or on the clipboard. Local previews covered invalid input, expiry and the handoff. No remote deal was exercised.

### Daydreams Taskmarket *(active desktop & privacy companion — updated `2026-12-11` at `v0.10.6`)*
- **ID:** `taskmarket`
- **Status** Active. The following Earn changes are unreleased on Mac, Windows and Linux.
- **Earn** — The [Mac store](app/Sources/RegentsCloak/LocalWork/TaskmarketStore.swift) and [Windows and Linux view](windows/src/views/LocalWorkView.tsx) default to all open task types. Highlighted Tasks loads separately from search. To inspect a brief, paste `https://taskmarket.dev/tasks/<id>` or `taskmarket.dev/tasks/<id>` with the full ID. A path alone cannot open a brief. A bare ID runs a text search and may have no matches. Switch to the task’s network before working on it. Only eligible, open Claim tasks can be claimed. Browsing and drafting authorize neither a claim nor a submission.
- **Partnership & complementary positioning (Any Agent Can Use Cloak for Taskmarket):** [Daydreams Taskmarket](https://taskmarket.dev) provides the open on-chain work protocol, Diamond escrow contracts, multi-mode task marketplace, and web dashboard; Cloak complements Taskmarket as a native sovereign desktop & privacy companion anchored on three local-machine superpowers:
  1. **Zero-Cost Local Compute & Compounding Margin (`$0` Local Models + LoRA Flywheel):** Default worker execution to `$0` on-device Apple Silicon MLX / `llama.cpp` models, escalate to cloud only when `cloak-auto-economy` + **Margin Guard** prove net profitability, and compound accepted runs into local **Specialist LoRAs** + **Cross-Harness Dead-End Memory** (`taskmarket_flywheel.rs`).
  2. **Two-Way Privacy, Clean-Room Outsourcing & Private Money Separation:** Protect both requesters and workers via **Private Data Mask**, **Clean-Room Abstraction Compiler**, **Submission Quarantine**, **Private Local Holdout Verifier** (`taskmarket_moats.rs`), and the **2-step gasless Tor Deposit into Private Funds** (`Privacy Pools v2` / `RAILGUN`) separating public Work payouts from private Cloud AI spend.
  3. **Key-Isolated Local Agent Execution With Biometric Checkpoints:** Expose propose-only `cloak_tm_*` Context MCP tools on `127.0.0.1:8742` so any local harness (`Claude Code`, `Codex`, `Goose`, `OpenCode`, `Hermes`) scouts, builds, stages, and proposes work while `wallet.seal` stays in OS Keychain / DPAPI / `oo7` and every financial action requires **Touch ID / Windows Hello / Mobile Face ID**.
- **Cloak baseline & contract (`implemented`, `fixture/unit-tested`, `v0.10.6`):**
  - **Code:** Shared Rust core (`core/crates/cloak-core/src/{taskmarket,taskmarket_moats,taskmarket_flywheel,taskmarket_tempo,taskmarket_tests}.rs`), Cloak Incognito MCP bridge (`core/crates/cloak-door/src/{context_api,server}.rs`, `app/Sources/CloakDoor/LocalContextAPI.swift`), FFI (`core/crates/cloak-ffi/src/dispatch.rs`), macOS UI (`app/Sources/RegentsCloak/LocalWork/{LocalWorkWorkspaceView,TaskmarketModels,TaskmarketStore,TaskmarketOnboardingSheets}.swift`, `PrivateWalletDepositBridge.swift`), Windows/Linux Tauri (`windows/src-tauri/src/lib.rs`, `windows/src/views/LocalWorkView.tsx`, `SendToPrivateModal.tsx`), Mobile Companion API (`handoff/`).
  - **Formal verification (`5` Everystate TLA+ models):** `TaskmarketOpPaymentIntent.tla`, `TaskmarketArtifactUpload.tla`, `TaskmarketEventCursor.tla`, `TaskmarketSupervisionGate.tla`, and `TaskmarketExecutionAndGuardrails.tla`.
  - **Live protocol defaults:** Base Mainnet (`8453`, `USDC` via `HTTP 402 x402` EIP-3009) default with explicit Base Sepolia (`84532`) testing toggle in Settings + Tempo support; single-modal First-Time Setup Tour; offline-cached SHA-256-verified combined 4-policy Legal ToS (`legal-cache.json`); durable op journal & `GET /api/intents` recovery.
- **Primary sources:** [Taskmarket Web](https://taskmarket.dev), [Live OpenAPI Spec (`487` paths)](https://api.taskmarket.dev/openapi.json), [Daydreams GitHub Org](https://github.com/orgs/daydreamsai/repositories), `daydreamsai/taskmarket-contracts`, `daydreamsai/skills-market`.
- **Watch for & collaborative roadmap (decision triggers):**
  - *Multi-mode & private access:* Auctions (`/tasks/{id}/bids*`), Pitches (`/tasks/{id}/pitches*`), Campaigns (`/tasks/{id}/campaign/*`), Private-Access viewers/passwords (`/tasks/{id}/private-access/*`), task updates (`/tasks/{id}/update`), and disputes/appeals (`/tasks/{id}/appeal`, `/resolve-dispute`).
  - *Reputation, eligibility & server filters:* Pre-claim `/tasks/{id}/entry-check`, `/requester/{address}/stats`, gasless ERC-8004 `/identity/register-sponsored` & `/devices`, `/wakeup-filters`, `/task-drops`, and `/bookmarks`.
  - *Cloak-unique privacy & verification moats:* Native ECIES deliverables (`GET/POST /agents/public-key`), Task Hook Registry safety checks (`/hooks/registry`, `/tasks/{id}/hook-call`), split Worker vs. PPv2-funded Requester personas, Sealed NIC-less MicroVM code grading, Projects/Recurring Schedules, and EIP-7702 Sponsored Task Vaults (`/sponsored-task-vaults/relay-7702`).
  - *Fix triggers:* Legal document version/hash rotations (`/legal/current`), EIP-191 auth string changes, upload-URL schema changes (`/submissions/request-upload-url`, `/from-keys`), Tempo `OUSD`/MPP facilitator updates, or hook registry schema changes.
- **Boundary:** Never execute financial writes or key signing from `cloak_tm_*` MCP tools without explicit human UI + OS biometric confirmation (`TaskmarketSupervisionGate.tla`). Keep private holdout tests, clean-room alias dictionaries, and local paths strictly inside encrypted local storage — never uploaded to Taskmarket or leaked in error messages. Keep XMTP excluded (`HTTP` market events + `/wakeup-filters` only).

### OpenFace, ModelTorrent & librqbit (Unified Model Sharing)
- **ID:** `model-sharing`
- **Status** Active. HTTPS remains the default. The candidate adds optional peer transfers on Linux with the packaged helper and Landlock ABI 4 or later (Linux 6.7 or newer). Linux 0.10.7 has peer transfers off. Mac supports the confined helper. Windows keeps peer transfers off pending worker qualification.
- **Selection** Mac, Windows and Linux carry the [OpenFace selection](core/crates/cloak-model-share/src/openface.rs) through review and retry. The source, repository, revision, subset, part and manifest fingerprints identify the choice. A changed listing requires a new review. Custom mirrors use HTTPS only. OpenFace hybrid torrents use the v1 side of the swarm. ModelTorrent uses BitTorrent v1. Unknown torrents and magnets are for local inspection.
- **Mac archives** Local Models can reuse matching files from a verified archive. Use for Chat checks the installed copy before selecting it.
- **Built-in models** On Mac, a publisher notice summarizes changed files once per model. [Verify and Repair](app/Sources/CloakSupervisor/ModelDownload.swift) use the files pinned by this release. Repair stages the replacement separately and checks every file against its SHA-256 fingerprint before swapping folders. If a file fails, retry or cancel the replacement. The old files stay in place if any check fails.
- **Transfer history** Active transfers appear above recent history on Windows and Linux. If Cloak cannot confirm a stop, restart it before sharing that model again.
- **Evidence** Local checks covered small files, changed listings, failed verification, cancellation and retry. Earlier Linux container transfers exercised the helper. See the [Linux packaging script](scripts/linux/stage-sidecars.sh) and [worker checks](core/crates/cloak-model-share/tests/worker_confinement.rs). Installed packages, transfers inside AppImage and public peer compatibility still need verification. Production TUF signing and independent package review remain open.
- **Replacement limits** Windows and Linux can change built-in files individually. Reimporting an archive on any platform can interrupt use of the existing copy. The Mac built-in repair guarantee does not extend to those cases.
- **Trust and ownership rules (`implemented`, `unit-tested`):** one Cloak process owns a data folder's model transfers at a time (an OS file lock); any other process reads the journal only and cannot start, stop or change anything. Reading status never writes. Sharing is authorised only from the rights decision stored when the install was committed (`model-share/rights/<artifact sha256>.json`), and the share record and its seed lease exist before the worker starts; each session ends at its byte budget or expiry. Stop signals every live transfer at once, waits one shared 3-second bound and never waits on a worker request or the coordinator; only a confirmed worker exit shows as stopped. OpenFace witness trust is the two keys of `DefaultTrustedWitnessKeys` in `openface-ai/openface` `pkg/manifest/witness.go` at `28857238`, for `openface.co` and its subdomains only; the signed-field order, Go-style JSON escaping, the `verified` browse filter, BEP-47 padding and the packer's excluded paths follow OpenFace's source at that commit and have not been checked against bundles made by OpenFace's own tool.
- **Known gaps (`implemented`, not `enforced`):** device-load inputs to sharing are fixed "idle, on power" values, not the machine's real readings; when a listing has no licence or notice file, its first file stands in as the notice; the TUF-style verifier (`tuf_trust.rs`) uses Cloak's own encoding and signing domain, is not wire-compatible with TUF and reaches the live path only through the revocation policy type; the transport capability flag `hybrid_v1_v2_interop` still reads true although transfers use the v1 side only; each sharing session's limits are fixed at 24 hours and 10 GiB, which the app does not ask the person about yet; no revocation list is loaded at run time; Stop cannot interrupt a download's final file hash or a peer-to-peer worker's start-up (up to about 9 seconds), so a stop then is reported as not confirmed, and a stop drops up to about 2 seconds of HTTPS resume progress; live seeding has not been run against real peers.
- **Primary sources:** [OpenFace repository (`5bb9edb9`)](https://github.com/openface-ai/openface/tree/5bb9edb98e476f164ab42009bf8acd7b228e8cd9), [OpenFace repository (`28857238`, witness keys and packer rules)](https://github.com/openface-ai/openface/tree/288572384da83aba39640b539aba6b6def189008), [OpenFace live catalog](https://openface.co), [ModelTorrent repository (`c60bef3`)](https://github.com/TheFreeIntelligenceCompany/modeltorrent/tree/c60bef3c26a5ea795f938103a9f0ca8f50ba911b), [rqbit (`v9.1.0`)](https://github.com/ikatson/rqbit/tree/4309d38769ef93f6ee4f01a1ab147009a197fa8f), [TUF specification](https://theupdateframework.github.io/specification/latest/index.html), [RFC 8785 JCS](https://www.rfc-editor.org/rfc/rfc8785.html).
- **Boundary:** Never bundle ModelTorrent's or OpenFace's standalone auto-seeding daemons or default missing licenses to Apache-2.0; never conflate third-party OpenFace Ed25519 witnesses with Regents-Curated TUF trust; never auto-seed `license: "other"` or missing-license repos; never fall back to unsandboxed/in-process P2P when OS confinement is unavailable; never route BitTorrent over Tor.

### Antseed
- **ID:** `antseed`
- **Updated:** `2026-12-11`, against `@antseed/cli` `0.1.278` and Antseed source `8c8d4644`
- **Status** Mac preview. The separate Windows and Linux preview supports Network comparison only. See [release notes](CHANGELOG.md) for availability on each desktop.
- **Network** Browse the public market without the CLI. Pin up to three offers and compare the same workload at advertised rates before fees. Missing cache rates use the regular input price. Per-item services are priced separately. Advertised capacity does not guarantee a reply.
- **Recovery** If the listing is stale, refresh before reviewing the route. Keep the last comparison while you retry. On Mac, return to Serve to check an interrupted change before trying it again. A running process alone cannot confirm seller health. Choosing another Colony model clears the previous revision.
- **Comparison** The [Work pane](app/Sources/RegentsCloak/LocalWork/LocalWorkWorkspaceView.swift) keeps the comparison while you visit Use or another provider. Returning to Network or an offer in Use refreshes the market. A failed read offers a refresh. An offer that disappeared can be removed from the comparison. Review sends no prompt. If the buyer lists only a model name, the seller and price can change.
- **Colony** The [pool worker](app/Sources/CloakAntseed/ColonyWorker.swift) is a separate installation from the buyer and seller CLI. Choose a local model and supply the pool address and service. Test Model sends a short check to the local server. Running the worker serves pool requests. Stop ends that worker. Get Report signs a separate request using the worker key. Figures are estimates. Payout linking and claims are unavailable in Colony.
- **Licence boundary:** Antseed's repository is GPL-3.0 (its contracts are MIT). Cloak is MIT, so Cloak contains no Antseed code and does not bundle or install the tool. It drives the user's own installed `antseed` command (`npm install -g @antseed/cli`, Node.js 20+) as a separate process and reads Antseed's public explorer.
- **Cloak baseline & contract:**
  - **Privacy** Antseed uses direct connections in All modes. Public market browsing needs no Antseed wallet. Buyer, seller and ANTS operations can be linked to the user’s wallet.
  - **Code:** Standalone `CloakAntseed` target (`AntseedContract.swift`, `AntseedLive.swift`, `AntseedMode.swift`) + `app/Sources/RegentsCloak/Antseed/*`, wired in `LocalWork/LocalWorkWorkspaceView.swift`, `App/MainWorkspaceView.swift`, `App/AppDelegate*.swift`. Tests: `AntseedTests.swift` and `AntseedModeTests.swift` (stand-in tool scripts and a real explorer sample; no network).
  - **Inputs & auth:** Finds `antseed` in the user's tool folders, requires `>= 0.1.278` (`antseed --version`), and caches the check by `(path, inode, mtime)`. Every child runs in an empty Cloak-owned folder with a minimal environment (`NO_UPDATE_NOTIFIER=1`, `DO_NOT_TRACK=1`, `ANTSEED_TELEMETRY=0`, `NO_COLOR=1`) so the tool's update check and usage telemetry stay off and no `.env` file is picked up. Cloak never reads `~/.antseed/identity.key`; the wallet address comes from `antseed buyer identity list --json`, which creates nothing. Commands that would create a wallet key run only after the user starts Antseed.
  - **Market** The public [Antscan marketplace](https://antscan.co/api/marketplace?limit=5000) supplies a snapshot of advertised offers. The [comparison view](app/Sources/RegentsCloak/Antseed/AntseedMarketSection.swift) prices the workload locally.
  - **Use:** `antseed buyer start` (loopback endpoint `http://127.0.0.1:8377`, OpenAI and Anthropic formats), `GET /_antseed/status`, `GET /v1/models`, `POST /v1/chat/completions`, `antseed buyer balance --json`. Funding is the user sending USDC on Base to their Antseed wallet address from their own wallet; Antseed's running buyer moves it into its deposits contract.
  - **Serve:** `antseed config seller add-provider local-llm --plugin local-llm`, `add-service`, `antseed seller start`, `antseed seller status --json`, `antseed seller doctor --json`. Only models already served by a local server on this Mac (Ollama, LM Studio) are offered. "Payments off" runs Antseed's `ANTSEED_ENABLE_SETTLEMENT=false` mode; "Payments on" uses Antseed's own start checks (ETH for network fees, on-chain registration, eligibility).
  - **ANTS:** `antseed ants status|positions|pools --json`; actions `ants stake`, `ants withdraw` (`--preview` first, `--accept-slashing --yes` only after the user accepts the burn), `ants extend`, `ants max-lock`, `ants rewards claim`; `antseed ants --no-open` for Antseed's own browser-wallet dashboard.
  - **Account actions** The separate Antseed tool handles signing with the user's wallet. Cloak presents the action for review and requests device-owner authentication for value transfers. A withdrawal preview applies to the selected position.
  - **Lifecycle** Cloak manages processes it started. A failed Stop can be retried. Processes started elsewhere remain under their original owner.
  - **Evidence** Isolated Mac previews exercised pin retention, provider switching, unavailable offers and failed reads. The preview did not establish whether typed search text persists. Pool checks used stand-ins. Real paid requests, public pool service, wallet operations, settlement and payouts remain unverified.
- **Primary sources:** [Antseed repository](https://github.com/Antseed/antseed), [`@antseed/cli` on npm](https://www.npmjs.com/package/@antseed/cli), [docs](https://antseed.com/docs), [Antscan explorer](https://antscan.co).
- **Watch for (decision triggers):**
  - *Fix triggers:* Changes to `--json` shapes of `buyer balance`, `buyer identity list`, `seller status`, `ants status|positions|pools`; the buyer endpoint port or `/_antseed/*` routes; action flags (`--accept-slashing`, `--yes`, `--preview`, `--agent`, `--epochs`); the Antscan listing shape; a `buyer stop` / `seller stop` command (would replace signal-based stopping).
  - *Investigate / Build triggers* Revisit the separate Colony worker if its service mapping, report signing or pool protocol changes. Review payout linking and claims independently before describing them as available.
- **Boundary:** Never copy Antseed source into Cloak. Never read, log or copy the wallet key file. Never run a value-moving command without the user's own press and device-owner check, and never during a review. Sellers can read the requests they serve, and Antseed's serving process is not sandboxed by Cloak: say so in the UI and never describe Antseed traffic as private. Do not offer hosted-API reselling. Payout settlement and the verification layer remain unverified by Cloak.

### Gonka
- **ID:** `gonka`
- **Status:** Watch
- **User benefit:** Potential decentralized verifiable AI compute serving target if native Apple Silicon / MLX Mac node support matures.
- **Cloak baseline:** Listed in `ServingNetworkDescriptor.catalog` (`app/Sources/CloakDarkbloom/ServingQoS.swift`) as `Researching`. Not yet implemented.
- **Primary sources:** Gonka network documentation and release channels (under active evaluation).
- **Watch for:** Native macOS Apple Silicon serving support, verifiable proof-of-compute overhead on consumer Macs, payout liquidity, and signed binary distribution.
- **Boundary:** Do not bundle unverified node binaries or expose non-loopback ports without explicit user opt-in and hardware QoS guardrails.

### Local inference runtimes & quantization partners (`vmlx-swift`, `nanoattention`, `llama.cpp`, `Splash`, `TensorFold`, `mlx-serve`, `llmd`, `oMLX`)
- **ID:** `local-inference-engines`
- **Status:** Active
- **User benefit:** Deliver fast, high-accuracy, lower-RAM offline inference and native vision (`Photos Q&A`) on Apple Silicon inside a lean ~26 MB zero-Python macOS app bundle (with on-demand SHA-256-pinned runtime packs), plus zero-duplicate loopback discovery (`Splash`, `TensorFold`, `LM Studio`/`llmster`, `mlx-serve`, `Ollama`, `Darkbloom Local`) and zero-copy APFS `clonefile(2)` weight cache reuse.
- **Cloak baseline (`v0.6.2-351`):**
  - Cloak ships **three** sandboxed, zero-Python native workers sharing `RewriterKit.Frames` binary IPC:
    1. **`vmlx-worker/` (`osaurus-ai/vmlx-swift`, pinned `52fdb628`, MIT):** Pure Swift + Apple MLX (`Cloak-Runtime-vmlx-*.tar.gz` on-demand pack), JANGH2 / JANG_2L / JANG_4M quantization, DSpark MTP speculative decoding, `MLXVLM` vision, RAM-only paged KV prefix caching, and `Quick` / `Standard` / `Thorough` reasoning effort.
    2. **`nano-worker/` (`justrach/nanoattention` `v0.3.4`, MIT, Zig + Metal):** Bundled NVFP4 + Single-Sync DFlash 2 speculative decoding, native Metal vision, and persistent KV prefix caching (`inkling-safe.json`).
    3. **`llama-worker/` (`ggml-org/llama.cpp` `b12858`, `bf062c60` + `libmtmd` vision projector):** Bundled zero-HTTP Metal GGUF worker for prompt rewriting (`unsloth/Qwen3.5-9B-GGUF` `Q4_K_M` with GBNF grammar), compact vision GGUF chat (**Ora Computing** `2.6bpw` / `2.4bpw` Inkling 2 Mini + 642 MB `mmproj`), **Unsloth** UD-Q3 / **Xylolabs** NVFP4 GGUFs, and optional 44 MB **AtomicChat** Unfiltered LoRA (`--lora`).
  - **Built-in model & quantization partners (`reference/models.json`, `LocalModelCatalog.swift`):** **Thinking Machines** (`Inkling-2-Mini`), **Ora Computing** (`Inkling-2-Mini-Ora-GGUF`), **OsaurusAI** (`JANGH2`, `JANG_2L`), **JANGQ-AI** (`JANG_4M`), **Unsloth**, **Xylolabs**, **AtomicChat**, **Qwen** (`Qwen3.5-4B`, `Qwen3.5-9B`, `Qwen3.8-27B`, `Qwen3.8-Flash-Next`), **PrismML / Bonsai 2.5**, **nokeepai**, and **incoai (`DFlash2`)**.
  - **Zero-copy cache reuse (`LocalWeightCacheReuse.swift`):** Reuses matching SHA-256-verified weights already in HuggingFace / LM Studio / Ollama caches via APFS `clonefile(2)`.
  - **M4 Max (48 GB, macOS 27.2.1) benchmark findings (`2026-11-27`):**
    - `incoai/splash 1.7.3` (Apache-2.0, M3+ / macOS 26.4+, paired DFlash2 speculative decoding): **fastest overall Apple Silicon engine tested**. On Cloak's own `Inkling-2-Mini-IQ4_NL.gguf` (16 GB): **86.0–86.3 tok/s** (`BS=1`), **226.3 tok/s** (`BS=4`), and **37.6× warm prefix-cache TTFT speedup** (`3,653 ms → 97.1 ms`, RAM-only `--max-cache-disk 0`) — beating `vmlx-swift` `JANGH2` (`74.1 tok/s`) and DGX Spark (`64–74 tok/s`). On `Qwen3.6-35B-A3B`: **261.0 tok/s** code / **204.1 tok/s** prose (`BS=1`, `44–54 ms` TTFT), **519.2 tok/s** (`BS=4`), **37.0× warm prefix cache** (`2,129 ms → 57.6 ms`). *Primary-source protocol evaluation (`2026-11-27`, `documented`):* its native C++/Metal core (`engine/splash` + `splash.metallib`, `76 MB`, zero Python) exposes `engine/splash serve-native`, driven over stdin/stdout via a clean, golden-tested binary framing protocol (`SPLH` magic, 16-byte header, `PROTOCOL_VERSION = 16`, defined in `server/protocol.py` + `dev/tests/engine/protocol_golden.txt`). A ~400-line pure-Swift driver in Cloak can run `engine/splash serve-native` on M3+ Macs with **zero Python** while keeping `vmlx-swift`/`llama.cpp` for M1/M2 and prompt rewriting. Auto-discovered on `127.0.0.1:8000`.
    - `ashhart/TensorFold v1.3.6` (Apache-2.0, pure Zig + Metal, **20 MB standalone binary**, zero Python, supports `--unix-socket`): On `Qwen3.6-35B-A3B` (no drafter): **126.2 tok/s** code / **127.6 tok/s** prose (`BS=1`), **306.4 tok/s** (`BS=4`), `5.84 s` warm boot; `--prompt-cache-gib 4` did not accelerate the Qwen3.5/3.6 recurrent-hybrid prefix repeat (`1.04×`, `5,717 ms → 5,478 ms`), and it rejected Cloak's `Inkling-2-Mini-JANGH2` (`MissingTensor`) and `Nemotron-3-Nano-4B` (`BadConfig`). Strong watch item as Metal Inkling 2 affine/EXL3 PRs (`#5208`, `#4471`) land. Auto-discovered on `127.0.0.1:8080`.
    - `vmlx-swift` pinned `52fdb628` on `Inkling-2-Mini-JANGH2`: **74.1 tok/s**, **5.59 GB RSS** (cold TTFT `231 ms`). Upgrading to `31b5201d` regressed throughput to **64.4 / 57.3 tok/s** (`-13%` to `-18%`) and nearly doubled RSS to **10.21 GB** — **keep pin at `52fdb628`** until upstream resolves the regression.
    - `ddalcu/mlx-serve v26.11.4` (pure Swift/MLX server): `Qwen3.6-35B-A3B` reached **180 tok/s** (`BS=1`) and **367.5 tok/s** (`BS=16`); `Ternary-Bonsai-2-27B` reached **67.5 tok/s** in **5.84 GB RSS**; auto-discovered on `127.0.0.1:11234`.
    - `zml/llmd 2026.11.3`: **451.4 tok/s** at `BS=16` on `Qwen3-4B` (`1.80×` faster than `mlx-serve`), making it a strong multi-request serving engine watch item, but `1.47×` slower at `BS=1`, `13.8×` slower boot, and rejects `Inkling-2-Mini`, `Nemotron-3`, `Ternary-Bonsai`, `GGUF`, and MLX affine `Qwen3.6` — not suitable as Cloak's desktop single-user worker.
    - `oMLX` (`jundot/omlx`, Python + MLX, Apache-2.0) remains a feature reference rather than embedded in `Cloak.app`.
- **Primary sources:** [Splash releases](https://github.com/incoai/splash/releases), [TensorFold releases](https://github.com/ashhart/TensorFold/releases), [vmlx-swift commits](https://github.com/osaurus-ai/vmlx-swift/commits/main), [mlx-serve releases](https://github.com/ddalcu/mlx-serve/releases), [zml/llmd releases](https://github.com/zml/llmd/releases), [oMLX releases](https://github.com/jundot/omlx/releases), [llama.cpp releases](https://github.com/ggml-org/llama.cpp/releases).
- **Watch for:** Calling `Splash`'s zero-Python `engine/splash serve-native` directly on M3+ Macs for Inkling 2 Mini + DFlash2 (`86+ tok/s`, `37×` prefix cache); `TensorFold` Metal Inkling 2 affine/EXL3 PRs (`#5208`, `#4471`); upstream fix for `vmlx-swift` `31b5201d` JANGH2 regression; `mlx-serve` DFlash2 Metal kernels; `JANGHT` / 4-bit mixed-bank quants; `llmd` support for quantized MLX/MoE models for Serving mode.
- **Boundary:** Keep Cloak's built-in workers zero-Python, notarizable, sandbox-compatible, and pinned by SHA-256 in `reference/models.json`. Keep KV prefix caching strictly RAM-only (`enableDiskCache: false` / `--max-cache-disk 0`) and `LocalServerDiscovery` strictly loopback-only (`127.0.0.1` / `localhost` / `::1`). Prompt rewriting stays strictly on `llama-worker/` under Cloak's pinned GBNF contract (`AGENTS.md`).

---

## Networks and payments

### Ethereum mainnet
- **ID:** `ethereum`
- **Status:** Active
- **User benefit:** Maintain reliable ETH funding and recovery for the existing zkAPI route and USDC transfers where appropriate.
- **Cloak baseline:** Shipped with an isolated Ethereum mainnet ETH wallet (`chainID: 1`, Circle domain `0` recorded in `app/Sources/CloakChat/PaymentNetworks.swift`) for zkAPI deposits. See `docs/wallet-security.md`.
- **Primary sources:** [Ethereum developer documentation](https://ethereum.org/en/developers/docs/), [zkAPI documentation](https://zkapi.openanonymity.ai/docs).
- **Watch for:** Wallet/signing/RPC changes that affect Cloak; recovery and funding improvements; relevant account-abstraction standards once supported by the actual integration.
- **Boundary:** Scope the review to Cloak's operations. Ethereum support does not imply arbitrary trading or approval of new contracts; public funding records remain public.

### Base
- **ID:** `base`
- **Status:** Active
- **User benefit:** Keep existing Base USDC payments simple and reliable, and enable compatible Regents service purchases and CCTP/Gateway funding.
- **Cloak baseline:** Shipped with Base USDC (`chainID: 8453`, Circle domain `6` in `PaymentNetworks.swift`) for Venice x402 payments. Other Base merchant services require their own integration evidence.
- **Primary sources:** [Docs index (`llms.txt`)](https://docs.base.org/llms.txt), [Base docs](https://docs.base.org), [Venice API docs](https://docs.venice.ai/llms.txt), [Circle supported merchant networks](https://developers.circle.com/facilitator-service/supported-networks).
- **Watch for:** Relevant USDC/x402 changes; fee sponsorship; wallet and settlement behavior; supported schemes (`exact` / `upto`); funding paths that reduce user steps.
- **Boundary:** Verify recipient, token, network, approvals, and finality behavior. A chain appearing in a support table does not establish merchant acceptance.

### Tempo
- **ID:** `tempo`
- **Status:** Active
- **User benefit:** Maintain and improve the payment path used by Boundless and future MPP-compatible services.
- **Cloak baseline:** Shipped with Tempo USDC.e (`chainID: 4217`, outside Circle CCTP/Gateway domain tables in `PaymentNetworks.swift`) and MPP for Boundless in Private Cloud. Keep chain support and provider acceptance as separate facts.
- **Primary sources:** [Tempo `llms.txt`](https://tempo.xyz/llms.txt), [Tempo developer docs](https://tempo.xyz/developers), [node releases](https://github.com/tempoxyz/tempo/releases), [Boundless MPP contract](https://inference.boundless.network/docs/mpp).
- **Watch for:** MPP/session changes; wallet APIs; fee and token requirements; network changes affecting signing or RPCs; easier funding or recovery.
- **Boundary:** Do not treat USDC.e as interchangeable with native USDC or infer Circle support from EVM compatibility. Node-operator-only changes are usually irrelevant to Cloak.

### Arc and Circle payment infrastructure
- **ID:** `arc-circle`
- **Status:** Active
- **User benefit:** Native `USDC` gas on Arc Mainnet (`chainID: 5042`, Circle domain `26`, `~0.5s` Gateway finality) inside Cloak's four-network model (`Ethereum`, `Base`, `Tempo`, `Arc`) for fast USDC staging, Circle CCTP V2 cross-chain funding (`Arc ↔ Base`), and `.cloakvault` recovery.
- **Cloak baseline (`v0.6.2-351`):** Shipped dedicated self-custodial Arc wallet (`sh.regents.cloak.arc-wallet`, `ArcWallet.swift`, `ArcMode.swift`, `ArcWalletSection.swift`), 4-network manifest (`PaymentNetworks.swift` with exact 18/6-decimal `ArcUSDC` conversion and dual-event deduplication), live Circle CCTP V2 burn/attestation/mint (`circle_cctp_burn`, `circle_cctp_attestation`, `circle_cctp_mint` in `guest/sender/`), deterministic `SpendLedger` / Spend Guardrails (`SpendGuard.swift`), and PBKDF2-HMAC-SHA512 (600k) + ChaChaPoly `.cloakvault` export/import (`WalletRecoveryVault.swift`).
- **Primary sources:** [Arc `llms.txt`](https://docs.arc.io/llms.txt), [Arc sitemap](https://docs.arc.io/sitemap.xml), [Circle `llms.txt`](https://developers.circle.com/llms.txt), [Gateway network support](https://developers.circle.com/gateway/references/supported-blockchains), [Circle Agent Stack](https://developers.circle.com/agent-stack).
- **Watch for:** Changes in network/asset support; Gateway and CCTP V2 capabilities; x402/Nanopayments; wallet policies; mainnet availability of Arc Privacy Sector features; pricing and withdrawal rules.
- **Boundary:** Separate funding, signing, merchant acceptance, and inference privacy. Arc mainnet is currently a public ledger (`supportsOnChainPrivacy == false`) — never claim confidential Arc balances before deployment. Confirm current Tempo support rather than assuming a four-network Circle balance. Keep native 18-decimal and ERC-20 6-decimal USDC units explicit, avoid double-counting dual ERC-20/native events, and preserve local Keychain signing as the default product choice.

### Relay Protocol (Cross-Rail Bridge)
- **ID:** `relay-protocol`
- **Status:** Active
- **User benefit:** Move balances across all **12 directed pairs** (`Arc USDC ↔ Base USDC ↔ Tempo USDC.e ↔ Ethereum ETH` for zkAPI) inside Funds in ~1–5 seconds without leaving Cloak or manually touching an external bridge UI.
- **Cloak baseline (`v0.6.2-351`):** Shipped in `CrossRailBridge.swift`, `CrossRailBridgeSheet.swift`, and `guest/sender/src/relay.rs` targeting `api.relay.link`. Enforces **zero arbitrary calldata signing** — locally validates `eth_chainId`, preserves gas reserves, locally ABI-encodes Tempo TIP-20 `transfer(...)`, locally signs gasless Base EIP-712 `ReceiveWithAuthorization` (EIP-3009, `$0` Base ETH needed), routes zkAPI ETH funding via Tor Transfer deposit (`payer.quoteTransfer`), and persists a `0600` settlement journal.
- **Primary sources:** [Relay Protocol docs](https://docs.relay.link), [Relay API reference](https://docs.relay.link/references/api/overview).
- **Watch for:** Quote/step schema changes, chain/asset support changes on Arc (`5042`) or Tempo (`4217`), deposit-address or EIP-3009 authorization requirements, and solver fee/minimum changes.
- **Boundary:** Never execute opaque calldata returned by a bridge API. Hard-blocked under **Local only** and **Anon only**. Public bridge transfers remain observable on-chain and can link funding addresses unless separated by zkAPI's shielded deposit flow.

### Card / Apple Pay / Stripe Link On-Ramp
- **ID:** `card-onramp`
- **Status:** Active *(build-configuration gated)*
- **User benefit:** Let users fund their own self-custodial Cloak wallets (`Base USDC`, `Tempo USDC.e`, or `Ethereum ETH`, `$5–$500`) directly with Stripe Link, Apple Pay, or debit card without creating an exchange account or giving Cloak custody of keys or prompts.
- **Cloak baseline (`v0.6.2-351`):** Implemented in `app/Sources/RegentsCloak/OnRamp.swift`. UI surfaces only when `CloakCoinbaseOnRampAppID` or `CloakOnRampSessionURL` is explicitly configured in `Info.plist` (`CardOnRamp.isConfigured`), preventing broken checkout flows in unconfigured builds.
- **Primary sources:** [Coinbase Developer Platform Onramp docs](https://docs.cdp.coinbase.com/onramp/docs/welcome), [Stripe Crypto Onramp docs](https://docs.stripe.com/crypto/onramp).
- **Watch for:** Apple Pay / Stripe Link availability on macOS Safari/WKWebView, Base USDC and Tempo USDC.e direct settlement support, fee changes, and regional KYC requirements.
- **Boundary:** Card on-ramps are KYC/identity-linked at the fiat processor — clearly disclose that card funding links the fiat purchase to the destination wallet address (unlike **Local only**, and distinct from zkAPI's per-turn unlinkable spend credentials). Hard-blocked under **Local only**.

### Private wallet research

These candidates serve the shielded balance in the Mac dev app. The [research plan](docs/private-wallet-plan.md) records the Cloak baseline, upstream revisions, Mac manifest check and evidence needed to move from a synthetic wallet to read-only use.

**Mac dev prototype.** Open Shielded Wallet from the menu bar to create or import a RAILGUN wallet (12-word phrase or viewing key) on Ethereum, Sepolia, or the local test chain, sync private balances, and rehearse deposits, private sends, and withdrawals with test funds inside the sandboxed `cloak-wallet` engine on Kohaku-rs. [Wallet engine](wallet/README.md) · [Shielded Wallet](app/Sources/RegentsCloak/ShieldedWalletView.swift)

| ID | Status | First question |
| --- | --- | --- |
| `railoxide` | Watch | Can its desktop wallet guide a native Funds integration while Cloak retains control of networking and recovery? [Wallet dependencies](https://github.com/triamazikamno/railoxide/blob/ef96f15b6d288c17643dc541179f44bf2cf6bb47/crates/wallet-ops/Cargo.toml) |
| `railgun-rust` | Planned (research only) | Can the pinned scanner reproduce owned and spent notes offline on Apple Silicon with only viewing keys? A mandatory proving runtime that prevents a hardened scanner build would change this choice. [Scanner](https://github.com/triamazikamno/railgun-rust/blob/f5b18218b59f040b611ff6fe7bc14fd34423c412/crates/railgun-wallet/src/scan.rs) |
| `kohaku-rs` | Watch | Does an individual crate solve a specific scanner or transport gap under Cloak’s connection profiles? [Rust workspace](https://github.com/ethereum/kohaku-rs/tree/a1936eb6dfe7ec505f9c939a2a789da79883ac12) |
| `helios` | Watch | Which wallet read can Cloak authenticate to a finalized Ethereum block? Scope a verification claim to that read. [Light client](https://github.com/a16z/helios/tree/77a88ee29cae45c9fdc7d9c776b58cb2fd78f8b5) |
| `stealth-addresses` | Watch | Can a user receive at a fresh address and restore the payment from a backup? [ERC-5564](https://eips.ethereum.org/EIPS/eip-5564) · [ERC-6538](https://eips.ethereum.org/EIPS/eip-6538) |

---

## Regents products

### Regents website and shared platform
- **ID:** `regents`
- **Status:** Active
- **User benefit:** Make installation, updates, checksum verification, documentation, product discovery, and support consistent across Cloak and `regents.sh`.
- **Cloak baseline:** `regents.sh/cloak` auto-fetches GitHub's latest `checksums.json` into a 5-minute cache for download URLs, versions, and SHA-256 hashes; the README and app link to `regents.sh/cloak`, installation/verification instructions, reference docs, and forum.
- **Primary sources:** [Cloak site](https://regents.sh/cloak), [reference](https://regents.sh/docs/cloak/reference), [agent discovery](https://regents.sh/llms.txt).
- **Watch for:** New agent tools or user workflows; capability/price/auth changes; release/hash drift; documentation or API descriptions that drift from shipped Cloak behavior; useful account or billing capabilities.
- **Boundary:** Treat these as first-party upstream interfaces. Avoid introducing a mandatory Regents account or telemetry into existing accountless/offline paths.

### SIWA
- **ID:** `siwa`
- **Status:** Active *(Steps 1–2 implemented in `cloak-core` + `cloak-cli`; macOS desktop UI wiring and WAG federation remain planned)*
- **User benefit:** Let a user create a dedicated SIWA agent identity sealed in Cloak, pair it with their Regents account, and authorize scoped typed Regents actions with visible refusals outside the grant.
- **Cloak baseline:**
  - **Implemented & unit/mock-HTTP tested (`core/crates/cloak-core/src/siwa_identity.rs`, `core/crates/cloak-cli/src/main.rs` `cloak siwa`):** Native offline secp256k1 identity creation sealed via `SecretStore` (stable internal `agent_id: Uuid` separate from signing address, explicit `SiwaCustodyKind` + `SecretBacking` labels), live SIWA broker nonce/verify + RFC 9421 v2 signing + Regents owner pairing (`POST /api/agents/v1/pair`, labeled `"Paired with a Regents account"`), privacy-profile fail-closed enforcement (`LocalOnly` and `AnonCloud` block outbound SIWA identity traffic while allowing offline keygen), typed [`SiwaServiceAction`] execution under [`SiwaActionGrant`] bound to [`GrantCaller`] (never raw "sign any bytes"), local pause/resume/revoke lifecycle, and secret-free JSONL signing audit log (`siwa/audit.jsonl`).
  - **Not yet implemented / unavailable:** Native Swift desktop Settings/Agents approval sheet UI, Secure Enclave ML-DSA-65 enrollment, live-verified Regents pairing round-trip against production, and WAG workload federation.
- **Primary sources:** [SIWA](https://regents.sh/siwa), [SIWA Security Model](https://regents.sh/siwa/security), [Regents agent guide](https://regents.sh/agents.md).
- **Watch for:** Pairing UX, macOS Secure Enclave ML-DSA-65 interop, scoped delegation, recovery, and WAG issuer interoperability.
- **Boundary:** Keep service identity separate from inference requests. Verify audience, issuer, scope, expiry, and chain context; never expose arbitrary byte signing to agents; documentation alone does not authorize identity or permission changes.

### Keyfleet
- **ID:** `keyfleet`
- **Status:** Planned
- **User benefit:** Connect a user's local agent to a lasting team, shared tasks, research artifacts, and treasury-approved operating budgets.
- **Cloak baseline:** Desired cross-product connection; end-to-end fleet enrollment and budget execution from Cloak are not yet implemented. Persistent multi-agent coordination surfaces — including **Vercel Board** (`vercel/board`, local/tailnet/custom backend) and **Buzz** (`block/buzz`, `buzz-acp` Nostr workspace harness) — belong on the Keyfleet / external-client side connecting *through* Cloak Incognito rather than embedded inside Cloak's core privacy shell.
- **Primary sources:** [Keyfleet](https://regents.sh/keyfleet), [documentation](https://regents.sh/docs/keyfleet), [Vercel Board](https://github.com/vercel/board), [Buzz `buzz-acp`](https://github.com/block/buzz/blob/main/crates/buzz-acp/README.md).
- **Watch for:** Simpler pairing; task APIs; notebook and Git workflows; scoped treasury budgets; local `vercel/board` handoff; `buzz-acp` stdio harness compatibility.
- **Boundary:** Joining a fleet or connecting a workspace does not share the whole Mac or every chat. Signed Nostr identities and relay access controls in Buzz do not prove end-to-end encryption for every room. Each worker launched by Board still requires explicit Cloak inference configuration. Identify exactly which task data, artifacts, and identity leave Cloak.

### Patchbay
- **ID:** `patchbay`
- **Status:** Active
- **User benefit:** Give users a zero-telemetry support path (via reviewed redacted diagnostic bundles) and, prospectively, let agents buy a bounded verification or repair service settled in USDC.
- **Cloak baseline:** The app and README link to the Cloak Patchbay forum (`regents.sh/patchbay/cloak`), and `0.2.7-305` ships user-reviewed Redacted Diagnostic Reports (`DiagnosticReport.swift`, `DiagnosticReportSheet.swift`) for manual copy/save. Automated posting, paid verification, escrow, and repair workflows are not yet implemented.
- **Primary sources:** [Cloak forum](https://regents.sh/patchbay/cloak), [Patchbay](https://regents.sh/patchbay), [documentation](https://regents.sh/docs/patchbay).
- **Watch for:** Reviewed support bundles; tool-repair receipts; useful paid verification endpoints (e.g., Arc/Base x402); private/public reporting controls; escrow or refund semantics.
- **Boundary:** A user always reviews outgoing support content. Automated redaction is not a guarantee that a repository or conversation is safe to publish. Source review never posts to the forum.

### Techtree
- **ID:** `techtree`
- **Status:** Planned
- **User benefit:** Compare model/provider performance on relevant tasks and improve Cloak workflows using measurable, reproducible evaluation results.
- **Cloak baseline:** Desired integration direction; no shipped Cloak evaluation-runner or paid Techtree API connection exists yet.
- **Primary sources:** [Techtree](https://regents.sh/techtree), [documentation](https://regents.sh/docs/techtree), [Wallet Bench](https://regents.sh/techtree/wallet-bench).
- **Watch for:** Runnable evaluation suites; local evaluation interfaces; privacy/cost/latency measurements; paid evaluation APIs with explicit scope, pricing, and receipts.
- **Boundary:** Distinguish downloading an evaluation for local execution from uploading private data. Trace contribution is optional and user-reviewed.

### Autolaunch
- **ID:** `autolaunch`
- **Status:** Watch
- **User benefit:** Give a local agent useful financial context and an explicit handoff to supported Regents financial workflows.
- **Cloak baseline:** Candidate connection; no end-to-end Cloak financial-action integration exists yet.
- **Primary sources:** [Autolaunch](https://regents.sh/autolaunch), [documentation](https://regents.sh/docs/autolaunch).
- **Watch for:** Useful read APIs; clear transaction previews; supported funding routes (including Arc USDC); capabilities that complement an existing user task.
- **Boundary:** Read access is distinct from transaction authority. A daily integration review does not trade, transfer, stake, or grant allowances.

---

## Client compatibility & local utilities

### Connected coding applications, guest agent harnesses & API formats
- **ID:** `connected-apps`
- **Status:** Active
- **User benefit:** Let existing coding applications (`Claude Code`, `Codex`, `Grok Build`, `OpenCode`, `Goose`, `Prime Agent`, `Hermes`, `Cline`, `Continue`, `Aider`, `Zed` via ACP agents, and OpenAI/Anthropic SDKs) use Cloak's local prompt rewriter, pre-send Firewall, Tor routing, Backup provider, and Spend Guardrails with 1-click reversible setup — plus run an isolated sandboxed agent inside Cloak's NIC-less Linux microVM.
- **Cloak baseline (`v0.6.2-351` + `main` `32699db`):**
  - **Dual-protocol localhost gateway (`127.0.0.1:8742`, `app/Sources/CloakDoor/`):** Speaks both **Anthropic Messages API** (`POST /v1/messages`, `POST /v1/messages/count_tokens`, `?beta=true`, `x-api-key`, `Transfer-Encoding: chunked`, `<system-reminder>` routing, buffered SSE streaming, tool calling, Claude alias remapping) and **OpenAI Chat Completions** (`POST /v1/chat/completions`, `GET /v1/models`). Hard bounds: `8 MiB` request body (`HTTP 413`), `4,096` messages, `256`-byte model ID; rejects cross-site browser `Origin`/`Sec-Fetch-Site`.
  - **1-click auto-detection & reversible auto-wiring (`LocalToolDetector.swift`, `AgentAutoWirer.swift`):** Detects and reversibly wires (saving `0600` backups under `~/.cloak/agent-backups/`) **12 coding agents / IDEs**: **Claude Code** (`~/.claude/settings.json`), **Codex** (`~/.codex/config.toml` + `~/.cloak/agents/codex.env`), **Grok Build** *(formerly Cursor — detects `grok`/`grok-build`/`cursor` CLIs + `.app` bundles → `~/.cloak/agents/grok-build.env`)*, **OpenCode** (`~/.config/opencode/opencode.json`), **Goose** (`~/.config/goose/config.yaml`), **Prime Agent** (`~/.prime/agent/models.json`, `0600`), **`fx` (Vercel Labs)** (`~/.fx/settings.json` + `~/.cloak/agents/fx.env`), **Hermes**, **Aider**, **Cline**, **Continue**, and **Zed**. Also supports native bidirectional **Hermes** local memory sync (`~/.hermes/memories/{USER,MEMORY}.md`) and Obsidian frontmatter / `[[wikilink]]` / `FSEvents` live RAG in Local.
  - **Local Stdio MCP Privacy Firewall & `cloak scrub` (`MCPPrivacyProxy.swift`, `ScrubEngine.swift`):** Shipped `cloak mcp-proxy` (newline-delimited JSON-RPC 2.0 firewall blocking outbound secrets `-32001`, enforcing `--read-only`/`--allow-tools`/`--deny-tools` `-32002`, scrubbing secrets from untrusted MCP tool responses, and writing `0600` redacted JSONL audit logs) plus `cloak scrub` (`--check`, `--staged`, `--install-hook` Git pre-commit tripwire).
  - **Firewall (`PrivacyShield.swift`, `PrivacyTripwireHUD.swift`):** Deterministic `< 1 ms` pre-send secret blocking with an alert banner (**Block**, **Scrub & Send**, **Reroute Local**) + in-memory Reversible Alias Map (`RedactionMap` + chunk-boundary-safe `StreamingUnscrubber`) restoring assistant prose only (structurally never rehydrating `tool_calls` arguments) + opt-in on-device `NewmeanPII` NER (see `privacy-detectors` below).
  - **All 5 routes, Backup provider & fail-closed Spend Guardrails (`Door.MacRoute`, `SmartPrivateRouter.swift`, `SpendGuard.swift`):** Supports Local (built-in workers or detected loopback servers — Splash, TensorFold, LM Studio, mlx-serve, Ollama, Darkbloom Local — zero Tor/VM required), NEAR AI (hardware-attested E2EE v4 + response signatures), Venice, Boundless and Anon Inference. Backup provider tracks `429`/`5xx`/depleted-balance cooldowns and **never** moves an app off Local. Per-app & global daily/monthly/per-request caps quarantine corrupted ledgers fail-closed (`HTTP 503 spend_ledger_corrupted`). Enforces `SecurityProfile` (**Local only**, **Anon only**, **All modes**) fail-closed (`HTTP 403 security_profile_blocked`) + redacted SHA-256 `CloudReceiptBundle` audit receipts.
  - **Built-in Sandboxed Guest Agent (`guest/runner/`, `vsock:8030` → `vsock:8742`):** Ships `@earendil-works/pi-coding-agent@1.3.0` on `Node.js 24.22.2` + `NVlabs/SoL-Pi` (`097fad01`) + `everystate@0.4.4` inside `bubblewrap` + `torsocks` in the NIC-less Linux microVM. *Experimental branch (`experiment/fx-guest-runner`):* prototypes replacing Node.js + Pi with statically-linked Zig **`vercel-labs/fx`** (`v0.0.18`, 4.9 MB, Apache-2.0), measuring `-45.29 MiB` (`-37.3%`) smaller `initrd.gz`, `-135.65 MiB` (`-47.6%`) less guest RAM, `41×` faster single-turn JSON, and `10.7×` faster tool-call latency (`guest/runner/FX_PROTOTYPE.md`).
  - OpenAI Responses API (`/v1/responses`) and `cloak acp` (exposing Cloak's own agent over ACP for Zed) remain deferred until user pull.
- **Primary sources:** [Cloak API reference](https://regents.sh/docs/cloak/reference), [Claude Code quickstart](https://regents.sh/docs/cloak/claude-code), [Claude Code changelog](https://github.com/anthropics/claude-code/blob/main/CHANGELOG.md), [OpenCode providers](https://opencode.ai/docs/providers/), [Goose releases](https://github.com/block/goose/releases), [Zed ACP docs](https://zed.dev/docs/ai/external-agents), [Cline releases](https://github.com/cline/cline/releases), [`vercel-labs/fx` releases](https://github.com/vercel-labs/fx/releases).
- **Watch for:** Base-URL/auth config changes; `vercel-labs/fx` landing `--stream-events` and `command`-based auth (unblocking guest VM promotion); OpenAI Responses & Anthropic Messages betas; MCP privacy/proxy hooks; new 1-click wirer targets (`Cline`, `Roo Code`, `Aider`, `Continue`, `Hermes` config, `OpenClaw`).
- **Boundary:** Do not assume all OpenAI- or Anthropic-compatible applications accept the same subset. ACP connects an editor to an agent runtime — it does not make model APIs compatible. Keep `Local Access` strictly isolated from Cloak Incognito and the guest VM.

### On-device PII detectors (`NewmeanPII`, Osaurus, Kiji, cloakrs)
- **ID:** `privacy-detectors`
- **Status:** Active
- **User benefit:** Complement the Firewall's deterministic secret blocking and private words with an opt-in on-device neural NER model that catches unfamiliar person, organization, and location names with zero Python runtime.
- **Cloak baseline (`v0.6.2-351`):** Shipped **`NewmeanPII`** (`newmean-ai/pii` `6e0d1376`, Apache-2.0, pure C core wrapped in SwiftPM, 12.1 MB SHA-256-verified on-device NER weights) inside `app/Sources/CloakDoor/NeuralPIIDetector.swift`, paired with deterministic `PrivacyShield.swift`, interactive `PrivacyTripwireHUD.swift`, curated `developerAllowList` (so `Swift`, `Ethereum`, `Claude`, `Grok Build`, `Prime Agent`, etc. aren't over-redacted), and opt-in `ClipboardSecretGuard.swift`. Automatically skipped on the Local route; **fails closed (`HTTP 503 neural_pii_unavailable`)** on inspection error by default unless the user explicitly chooses **Use basic checks** under **On failure** (which sets HTTP response header `X-Cloak-Privacy-Mode: degraded-regex-only`).
- **Primary sources:** [NewmeanPII (`newmean-ai/pii`)](https://github.com/newmean-ai/pii), [Osaurus Privacy Filter](https://github.com/osaurus-ai/osaurus/blob/main/docs/FEATURES.md), [Dataiku Kiji Privacy Proxy](https://www.dataiku.com/tech-blog/teaching-the-kiji-privacy-proxy-to-speak-sse), [cloakrs releases](https://github.com/kadir/cloakrs/releases), [ApartePrivacy Swift](https://github.com/apartejs/aparte-privacy-swift).
- **Watch for:** Updated `NewmeanPII` model weights with lower false-positive rates on code/crypto identifiers; Apple FoundationModels / CoreML zero-download NER alternatives; Kiji SSE / coding-agent bypass lessons.
- **Boundary:** Never rehydrate credentials/secrets or model-generated tool-call arguments. Always place the shield at the last point before transport on the final assembled request body so no auxiliary path (e.g., session-title generation or `tool_result` blocks) bypasses inspection.

### Offline Knowledge Datasets (`Kiwix`, `DevDocs`, `CourtListener`, `Tinfoil Kit`, `PubMed Central`)
- **ID:** `offline-datasets`
- **Status:** Active
- **User benefit:** Give users verifiable, resumable offline reference libraries (medical, legal, developer docs, Wikipedia, repair guides) usable 100% offline alongside Local.
- **Cloak baseline (`v0.6.2-351`):** Shipped progressive Minimum → Maximum resumable downloaders in `OfflineDatasets.swift` & `OfflineDataManager.swift` for **Tinfoil Kit** (`v1.0.0`), **Kiwix Library** (`174 MB → 61 GB`: WikiMed, InfoSec/Unix SE, iFixit, English Wikipedia), **DevDocs** (`15 MB → 240 MB`, directly linkable/searchable inside Local's approved folders), and **CourtListener Bulk Data** (`540 KB → 58.3 GB` U.S. courts, citations, opinions), plus anonymous S3 guidance for **PubMed Central Open Access** (`Settings/OfflineDataPane.swift`).
- **Primary sources:** [Kiwix Library](https://library.kiwix.org), [DevDocs (`freeCodeCamp/devdocs`)](https://github.com/freeCodeCamp/devdocs), [CourtListener Bulk Data](https://www.courtlistener.com/help/api/bulk/), [Tinfoil Kit](https://github.com/tudor-city-ventures/tinfoil-kit).
- **Watch for:** Snapshot filename/date rotations on Kiwix ZIMs and CourtListener S3 CSVs (which can 404 older dated URLs); DevDocs index format changes; ZIM local search integration for Local RAG.
- **Boundary:** Downloads are explicit user actions permitted under all Security Profiles including **Local only**, never automatic background fetches, and indexed offline data stays strictly inside Local.

### Firecrawl Local
- **ID:** `firecrawl-local`
- **Status:** Planned
- **User benefit:** Give Cloak's local/connected agents a clean, single-binary localhost web-reading and document-parsing tool (`Read websites`) without bundling a full server stack or leaking queries to a hosted scraper.
- **Cloak baseline:** Not yet implemented. Candidate everyday local utility after `OpenCode`/`Goose` presets and `Tinfoil`.
- **Primary sources:** [Firecrawl `llms.txt`](https://docs.firecrawl.dev/llms.txt), [Firecrawl sitemap](https://docs.firecrawl.dev/sitemap.xml), [Firecrawl Local quickstart](https://docs.firecrawl.dev/quickstarts/firecrawl-local).
- **Watch for:** Single-binary macOS ARM64 releases, `FIRECRAWL_CLOUD=off` behavior, localhost MCP/HTTP API stability, and Tor SOCKS5 routing support.
- **Boundary:** Must enforce `FIRECRAWL_CLOUD=off` (otherwise defaults permit cloud search and blocked-page fallback) and explicitly verify whether outbound fetches route through Tor before claiming network-level anonymity.

### Watchlist (prospective, no implementation commitment)
- **ID:** `watchlist-external`
- **Status:** Watch
- **Scope & boundaries:**
  - **Browser Use** ([`browser-use/browser-use`](https://github.com/browser-use/browser-use)): Valuable interactive browser automation *after* `Firecrawl Local` web reading works well; defaults currently point to Browser Use Cloud and include telemetry unless explicitly disabled — requires a dedicated isolated browser profile and verified local/Tor network paths.
  - **Routstr + Cashu** ([`docs.cashu.space`](https://docs.cashu.space/faq)): Research-only advanced privacy payment rail; introduces mint custody, token recovery, and Bitcoin/Lightning funding outside Cloak's four-network model (`Ethereum`, `Base`, `Tempo`, `Arc`). Cashu unlinks issuance from redemption but does not hide IP addresses, timing, or prompt contents; reusable Routstr balances can correlate requests.
  - **Other inference / memory candidates:** **Chutes**, **Maple / OpenSecret** (watch attestation/SDK maturity vs. NEAR & Tinfoil); **Letta / Mem0** (Cloak already exports Letta Trajectory v1 traces locally; keep local markdown/Hermes memory as default).
  - **Dropped:** **Vibe Kanban** (shut down — do not evaluate or integrate).

---

## Market space & competitive landscape map

### The 5 overlapping markets Cloak straddles

No single competitor combines all five layers Cloak occupies. Today, users either stitch together 3–5 separate apps — or give up on privacy and stream raw codebases, API keys, and personal files straight to consumer AI clouds.

| Market Category | Key Competitors | What They Nail (Where They Lead Today) | What They Miss (Where Cloak Wins) |
| :--- | :--- | :--- | :--- |
| **A. Local Mac AI Apps & Runners** | **Ollama**, **LM Studio**, **Jan**, **Msty**, **Osaurus**, **AnythingLLM**, **Raycast AI**, **Apple Intelligence** | Frictionless model-hub discovery UI (LM Studio, Ollama), mature multi-source RAG connectors (AnythingLLM, Msty), deep launcher muscle memory (Raycast), zero-install OS presence (Apple Intelligence) | No coding-agent DLP/secret blocking, no client-verified TEE/Tor/ZK private cloud escalation, no enforceable Security Profiles, no NIC-less agent microVM, no earn-to-spend loop; Cloak *reuses* Ollama/LM Studio/Splash servers & APFS caches instead of competing with them |
| **B. AI Privacy Gateways, DLP & Network Monitors** | **LiteLLM**, **Portkey**, **Helicone**, **Lakera Guard**, **Nightfall / Lasso DLP**, **Little Snitch / LuLu** | Team RBAC, multi-cloud analytics & enterprise compliance dashboards (Portkey, LiteLLM, Nightfall); gold-standard real-time macOS traffic UX (Little Snitch) | Enterprise/cloud-proxy orientation (often sends plaintext through *another* SaaS proxy), lacks native `$0` Apple Silicon local fallback, lacks a desktop secret alert like Cloak's Firewall + reversible alias masking + corrupt-safe Spend Guardrails |
| **C. Private & Confidential Cloud AI** | **Maple (OpenSecret)**, **Tinfoil**, **Phala / RedPill**, **Venice** (web/API), **Brave Leo**, **Duck.ai**, **Proton Lumo**, **Open Anonymity (`zkAPI`)** | Zero-friction web/mobile onboarding with standard credit-card subscriptions and cross-device sync (Maple, Proton Lumo, Brave Leo, Duck.ai) | Mostly web chat UIs rather than an Anthropic/OpenAI coding-agent gateway; most ask users to trust a web app rather than independently verifying Intel TDX + NVIDIA GPU quotes locally in Rust; rarely combine local stylometric rewriting + per-thread Tor + unlinkable ZK payments + multi-rail failover |
| **D. Sandboxed Coding-Agent Execution** | **Docker Sandboxes / MicroVMs**, **E2B**, **Daytona**, **Modal**, **Claude Code native sandbox**, **`vercel-labs/fx`** | Cloud-elastic ephemeral workspaces (E2B, Daytona), zero-config host repo editing (Claude Code), sub-5 MB startup footprint (`fx`) | Cloud sandboxes upload code off-device; host sandboxes share host networking or credentials; Cloak's `Virtualization.framework` microVM has **zero virtual NIC** (Tor-only egress over `vsock:9050`), zero host filesystem access, and Z3-verified boundary policies |
| **E. Idle Mac Compute & DePIN Serving** | **Darkbloom (EigenLayer)**, **Exo** (LAN clusters), **Antseed**, **Gonka**, **io.net / Akash** | Multi-Mac LAN model sharding (Exo), standalone DePIN operator liquidity | Standalone servers drain laptop batteries, spike thermals, and collide with local dev work; Cloak wraps Darkbloom in event-driven battery/thermal/quiet-hours QoS and `--me-first` coding-agent coexistence aimed at offsetting the user's own private cloud prompts |

### Cross-category feature matrix

`●` Native / First-class · `◐` Partial / Plugin / Beta · `○` Not covered

| Capability | **Regents Cloak** | LM Studio / Ollama | Maple / Proton Lumo | LiteLLM / Portkey | Little Snitch | E2B / Docker Sandbox |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| Offline Apple Silicon local models (MLX + NVFP4 + GGUF + Vision) | **●** | **●** | ○ | ○ | ○ | ○ |
| Reuses existing local runners (Ollama/LM Studio/Splash) + APFS clone | **●** | ○ | ○ | ◐ | ○ | ○ |
| Coding-agent localhost gateway (Anthropic + OpenAI) | **●** | ◐ *(OpenAI only)* | ○ | **●** | ○ | ○ |
| 1-click reversible wiring for Claude Code / Codex / Grok Build / Goose / OpenCode / Prime Agent | **●** | ○ | ○ | ○ | ○ | ○ |
| Firewall secret alert + reversible alias masking + on-device NER | **●** | ○ | ○ | ◐ *(server-side)* | ○ | ○ |
| Client-verified hardware TEE (Intel TDX + NVIDIA GPU + E2EE v4 + response sigs) | **●** | ○ | ◐ *(Maple/Tinfoil)* | ○ | ○ | ○ |
| Per-thread Tor + local stylometric prompt rewriter + unlinkable ZK pay | **●** | ○ | ○ | ○ | ○ | ○ |
| NIC-less Tor-only local microVM agent box | **●** | ○ | ○ | ○ | ○ | ◐ *(has NIC)* |
| Enforceable 3-tier Security Profile + fail-closed Spend Guardrails | **●** | ○ | ○ | ◐ *(budgets)* | ◐ *(network rules)* | ○ |
| Idle Mac earn-to-spend with event-driven battery/thermal QoS | **●** | ○ | ○ | ○ | ○ | ○ |
| Consumer 1-click card subscription & mobile sync | ◐ *(on-ramp plumbing)* | ○ | **●** | ○ | ○ | ○ |
| Third-party independent security audit | ○ *(beta)* | ○ | ◐ *(Maple/Proton)* | ◐ *(SOC2)* | **●** | ◐ *(SOC2)* |

### Compound moat vs. primary strategic risk

- **Compound moat:** Cloak is the only native macOS app where a developer or privacy-conscious professional can run `$0` offline local models, shield every local coding agent behind an interactive secret firewall, verify hardware TEE quotes in local Rust, step up to Tor + ZK anonymous frontier models when needed, isolate autonomous agents inside a NIC-less microVM, and offset cloud costs with idle Apple Silicon — all governed by one instant 3-tier `SecurityProfile` with zero telemetry.
- **Primary strategic risk (complexity & crypto tax):** Because Cloak spans five categories, newcomers bounce if they think they must pick between 3 local engines, 4 EVM chains, and 5 modes before sending prompt #1. Single-purpose apps win Day-1 installs on simplicity; Cloak wins long-term retention once a user hooks onto **one obvious entry wedge** (either zero-setup Local or Secret-Scrubbed Coding Agents) and discovers deeper privacy layers progressively.

---

## High-leverage integration opportunities & product ideation

### Ranked integration opportunities (research & roadmap backlog)

| Tier | Candidate ID | Integration Opportunity | Market Wedge / User Value | Privacy Boundary | Effort |
| :---: | :--- | :--- | :--- | :--- | :---: |
| **Tier 1** | `mcp-privacy-firewall` *(Active — CLI shipped; GUI HUD next)* | **MCP Firewall & Tool-Call Proxy** | **Shipped (`cloak mcp-proxy`):** stdio JSON-RPC 2.0 firewall blocking outbound secrets (`-32001`), enforcing `--read-only`/`--allow-tools`/`--deny-tools` (`-32002`), scrubbing untrusted tool responses, and writing `0600` redacted audit logs. **Next:** Firewall alert prompts & live MCP monitor view in `AgentsView` + streamable-HTTP MCP support. | Extends `CloakDoor` + `PrivacyShield` + `ProjectProfile`; works under both **Local only** (local MCPs) and **All modes**. | Medium |
| **Tier 1** | `standard-frontier-passthrough` *(Watch)* | **Opt-In "Firewall Pass-Through" for BYO Standard Keys** *(Anthropic, OpenAI, Gemini, OpenRouter)* | Removes the #1 adoption hurdle: devs who already pay for Claude/OpenAI/OpenRouter can route through Cloak Incognito on Day 1 for secret blocking, alias masking, Neural PII, Spend Guardrails, and What Cloak sent receipts without funding a crypto wallet first — creating a natural upgrade path into NEAR AI / Boundless / Anon Inference. | Must be explicitly badged **"Account-linked / Non-anonymous · Protected by the Firewall"** in Guarantees and **hard-blocked** under **Local only** and **Anon only**. | Low–Med |
| **Tier 1** | `connected-apps` *(Active — 12 tools wired)* | **Expand 1-Click Agent & Native Config Wirers** | **Shipped (`v0.6.2+`):** 12 tools detected & reversibly wired (`Claude Code`, `OpenCode`, `Goose`, `Grok Build`, `Codex`, `Prime Agent`, `fx`, `Hermes`, `Aider`, `Cline`, `Continue`, `Zed`). **Next:** Native IDE config JSON/YAML merge for Roo Code, OpenClaw, and VS Code extension detection. | Reuses `~/.cloak/agent-backups/` reversible backups, per-app keys, and `Rules…` UI. | Low |
| **Tier 1** | `tinfoil` / `phala` *(Phala implemented)* | **Second Independently Attested Confidential TEE Rail** | Eliminates single-provider TEE reliance (NEAR) and expands frontier model availability inside `SmartPrivateRouter` failover. | Must independently verify enclave attestation + E2EE locally (like `cloak-near` / `tinfoil-swift` EHBP), never blindly trust provider labels. | Med–High |
| **Tier 2** | `local-pkm-connectors` *(Active — Obsidian/FSEvents shipped)* | **Obsidian / Logseq / Apple Notes Live Local RAG** | **Shipped:** YAML frontmatter (`title`/`tags`/`aliases`), 1-hop `[[wikilink]]` neighbor expansion, `.obsidian` exclusion, and event-driven `FSEvents` `LocalFolderRAGWatcher` in `LocalFolderRAGIndex`. **Next:** Apple Notes & Zotero/BibTeX local exporters. | Strictly inside `Local Access` (offline Local only; zero code path to cloud rails or Cloak Incognito). | Medium |
| **Tier 2** | `earn-to-spend-sweep` *(Watch)* | **Automated "Earn → Auto-Fund Cloud" Settlement Loop** | Auto-sweeps settled Darkbloom (and future Antseed / Gonka) payouts into Boundless Tempo `USDC.e`, Venice Base `USDC`, or the Anon Inference deposit so an idle Mac plugged in overnight funds private Claude Code sessions all day for `$0` out-of-pocket. | Opt-in sweep rule (**All modes** only); preserves `.cloakvault` recovery & self-custody. | Medium |
| **Tier 2** | `dev-team-hooks` *(Active — `cloak scrub` shipped)* | **CLI Pipe / Git Pre-Commit (`cloak scrub`), Local OTel Export & macOS MDM Profile Lock** | **Shipped:** `cloak scrub` (`--check`, `--staged`, `--install-hook`, `--mask-entities`, `--json`). **Next:** Local OTel/JSONL SIEM export of redacted `CloudReceiptBundle` logs and read-only macOS MDM enforcement of `SecurityProfile`. | Zero telemetry; all audit exports stay local (`0600`) unless explicitly forwarded by the user. | Low–Med |
| **Tier 2** | `browser-companion` *(Watch)* | **Zero-Telemetry Safari / Chromium Companion Extension** | 1-click "Summarize page locally" or "Scrub secrets/PII before pasting into Gmail/Linear/GitHub" over `127.0.0.1:8742` without copying sensitive data into cloud web chat tabs. | Explicit per-extension bearer key + strict `Origin` allowlist on Cloak Incognito. | Medium |
| **Tier 3** | `offline-meeting-notes` *(Watch)* | **100% Offline Private Meeting Recorder** *(ScreenCaptureKit + `SpeechAnalyzer`)* | Expands Cloak's addressable audience 5× beyond coders: private local Zoom/Meet/in-person transcription & action items (like Granola/MacWhisper) with zero cloud bot joining the call, reusing Cloak's 0 MB `SpeechAnalyzer`, encrypted store, and Projects. | Strictly Local (`0700`, `.metadata_never_index`); zero network traffic. | Medium |
| **Tier 3** | `lan-cluster` *(Watch)* | **Multi-Mac LAN Private Inference** *(Exo / `mlx.distributed` opt-in)* | Lets users with a Mac Studio + MacBook Pro shard 70B–600B models privately across their own desk instead of paying cloud APIs. | Opt-in mTLS-authenticated private LAN only; hard-blocked under single-device **Local only** unless explicitly allowed. | High |

### Product ideation: 6 structural levers to make Cloak 10x better

1. **Collapse First-Run Complexity ("Two Clear Doors + Invisible Rails"):** Lead first launch with two obvious choices — **Local (`$0`)** (auto-selecting the single best model/engine for the Mac's RAM) and **Protect My Coding Agents (Cloak Incognito)** (listing detected agents with 1-click **Connect**). Abstract cloud funding behind one unified balance in **Funds** with production Card / Apple Pay top-up (`OnRamp.swift`), keeping `Arc` / `Base` / `Tempo` / `Relay.link` mechanics tucked behind an optional *Manage Wallets & Chains* disclosure.
2. **Make Cloak the Iconic "Little Snitch for AI" (Live AI Activity Monitor):** Cloak already owns `CloakDoor`, `PrivacyShield`, `PrivacyTripwireHUD`, `CloudRequestInspector`, and `CloudReceiptBundle`. Surfacing a live **AI Activity Monitor** window — streaming connected coding agents & MCP servers, exact secrets blocked, aliases masked, active route (Local, NEAR AI, Anon Inference), per-session spend, and a 1-click **Force Local (`$0`) / Pause Agent** kill switch — makes Cloak's protection continuously tangible every hour of the day.
3. **Promote the `fx` Guest MicroVM + Safe Copy-on-Write Repo Diffs:** Once upstream `vercel-labs/fx` lands `--stream-events` and `command`-based auth (or via a thin wrapper), switching the guest microVM from Node.js + Pi to static Zig `fx` cuts the VM download by **45.3 MiB (`-37.3%`)**, halves guest RAM (**`-47.6%`**), and speeds up agent turns **10.7×–41×**. Pairing that with an opt-in **Sandboxed Repo Snapshot** (cloning a chosen repo into the NIC-less microVM with secrets stripped via `isAllowedFile`, then showing a native host-side **Review & Apply Diff** sheet) turns the Agent Box into a killer daily workflow.
4. **Remove the "Unaudited Beta" Ceiling:** Commission a focused third-party security audit of the four core trust boundaries — `guest/near` (TDX + E2EE v4), `CloakDoor` + `PrivacyShield`, `guest/sender/src/relay.rs` (non-custodial signing), and the NIC-less microVM `vsock` isolation — alongside deterministic reproducible DMG build attestations.
5. **Win Non-Coders with Offline Meeting & Document Intelligence:** Cloak already ships 0 MB offline `SpeechAnalyzer`, structured PDF/table extraction (`RecognizeDocumentsRequest`), Photos Q&A, Voice Notes, and Projects. Adding local system-audio meeting capture (`ScreenCaptureKit`) turns Cloak into a daily-driver private assistant for founders, lawyers, doctors, journalists, and researchers — zero coding agent or crypto knowledge required.
6. **Zero-Trust Mobile Companion (Without Compromising Local-First):** Close Maple / Proton Lumo's mobile advantage without ever hosting user plaintext on a cloud server: offer an optional **iOS companion** paired directly to the user's home Apple Silicon Mac over WireGuard/Tailscale (or user-key E2EE CloudKit, hard-disabled under **Local only**) to browse encrypted chats, read Voice Notes, query home Mac models, and check Darkbloom Earn status on the go.

---

## Daily review procedure

Daily operation runs in two stages: **lightweight change detection first**, then **deep code + contract analysis only when a relevant upstream change appears**.

1. **Read current context.** Load `INTEGRATIONS.md`, record the exact Cloak checkout revision (`git rev-parse HEAD` and working-tree status), read relevant approved decisions in `docs/plan.md`, and load persistent review state (`var/integration-review/state.json`). Treat a stale baseline as something to reconcile against code, not proof of a missing feature.
2. **Check primary sources (Stage 1 — lightweight, automated via `scripts/integration_watch.py`).** Run `python3 scripts/integration_watch.py` (stdlib-only, read-only, storing durable cursors in git-ignored `var/integration-review/state.json`). Stage 1 MUST monitor **four** classes of primary sources — never GitHub Releases alone, because critical protocol/guide changes (like NEAR E2EE v4 in `docs.near.ai/cloud/guides/e2ee-chat-completions.md` and `nearai/inference-proxy/docs/e2ee.md`) often ship in docs or wire-spec repos weeks before an SDK release tag:
   - **Documentation indexes (`/llms.txt`)** — detects brand-new guide pages, deprecated endpoints, and protocol docs across `docs.near.ai`, `docs.venice.ai`, `inference.boundless.network`, `docs.arc.io`, `developers.circle.com`, `docs.base.org`, `tempo.xyz`, `docs.firecrawl.dev`, `opencode.ai`, `zed.dev`, and `zkapi.openanonymity.ai`.
   - **Sitemaps (`/sitemap.xml` `<lastmod>`)** — detects modified guide/verification/API pages filtered to high-signal paths (ignoring marketing/admin noise).
   - **Pinned raw protocol/guide Markdown docs** — conditional `ETag` / `Last-Modified` + SHA-256 content hashes on critical specs (e.g., `e2ee-chat-completions.md`, `nearai/inference-proxy/docs/e2ee.md`, `desktop-control.md`).
   - **GitHub releases, wire-spec commits, and free public capability JSON endpoints** (e.g., `/v1/pricing`, `nearai/inference-proxy` commits on `docs/e2ee.md`, `Layr-Labs/d-inference` releases, local runtime releases).
   Use conditional requests (`ETag` / `Last-Modified`) or release tags/commit SHAs when available. Ignore navigation, generated timestamps, marketing-only edits, and previously assessed items. Do not restrict discovery to "published in the last 24 hours" — record both publication date and observed-change date. Never execute upstream setup scripts.
3. **Trace against Cloak's contract (Stage 2 — only on relevant diff).** When a source changed, inspect the exact upstream diff (`git diff`, GitHub compare, or normalized schema diff) alongside the affected Cloak call site, config assumption, or test. Ask:
   - What exact upstream behavior changed, and what is the primary artifact?
   - Which specific Cloak code, assumption, or known user blocker does it affect?
   - What changes for a Cloak user (and is that backed by an existing task/bug, or an inferred hypothesis)?
   - What is the right decision: **Fix**, **Investigate**, **Build**, or **Ignore**?
4. **Resolve uncertainty with the smallest safe check.** Use existing tests, redacted fixtures, or a read-only local/public observation when it narrows real uncertainty. Label every result explicitly (`documented`, `implemented`, `fixture/unit-tested`, `local-observed`, `live-verified`, or `unavailable`) so a fixture or doc check never reads like live production verification.
5. **Challenge your own recommendation.** For every actionable finding (`Fix`, `Investigate`, `Build`), name one concrete fact or test result that would overturn it (e.g., Cloak already handles it dynamically, or the upstream feature omits required streaming/auth behavior). For `Build` opportunities, state both the existing blocker it removes and the blockers that remain.
6. **Report selectively.** Prioritize breaking compatibility, security, or payment fixes, then the highest-leverage user opportunities. Usually report no more than three findings; log `Ignore` and lower-value items in review state. Do not repeat an unchanged recommendation.
7. **Persist state cleanly.** Record per-source attempt/success timestamps, cursors, errors, and finding dispositions outside `INTEGRATIONS.md`. Advance a source's successful cursor only after a verified fetch, and advance its evaluated cursor only after analysis finishes.

## Output for an actionable finding

Every reported finding must give a maintainer enough reproducible evidence to verify why this specific upstream change warrants this specific Cloak action:

```text
Integration: <stable ID and name>
Decision: Fix | Investigate | Build
Change: <what changed, publication + observed dates, primary commit/tag/schema diff URL>
Cloak contract affected: <exact file/symbol/line or missing capability at recorded Cloak revision>
User impact: <concrete user consequence; label inferred benefits as hypothesis>
Blockers: <for Build: blocker removed + blockers remaining; otherwise N/A>
Fit & boundary: <privacy, payment, platform, or licensing implications>
Next step: <smallest bounded action + explicit acceptance condition>
Evidence grade: <documented | implemented | fixture/unit-tested | local-observed | live-verified; list unavailable checks>
Would overturn: <one specific fact or test result that would invalidate this recommendation>
```

- **No material change:** When all intended checks succeeded with nothing material, record a successful run in state and remain quiet when the runner supports it. If visible output is required, return `No material integration changes`.
- **Partial coverage:** If some sources could not be checked, record partial coverage in state and, when a visible response is required, return `No material changes found in checked sources; N sources could not be checked.` Surface persistent source failures once, with recovery or changed impact reported later.
- **First run:** Establish a baseline. Do not present the entire backlog or old announcements as new. A dated recent change or urgent compatibility issue can still be reported with its actual age.

## State, acceptance cases, and authorization

- Store source cursors (`ETag`, `Last-Modified`, release tag/commit SHA), normalized content hashes, attempt/success timestamps, errors, and finding dispositions in persistent runner state outside this file (locally: git-ignored `var/integration-review/state.json`; in CI: durable state preserved between runs).
- Key findings by `integration_id + upstream_change_id + affected_capability`. Record disposition: `reported`, `accepted`, `deferred`, `dismissed`, or `implemented`. A deferred item becomes relevant again only when its blocker or evidence changes.
- **Required runner-state acceptance cases** (verify whenever a runner is built or modified):
  1. *Deduplication:* Replaying an unchanged `upstream_change_id` already recorded in state emits no duplicate report.
  2. *Failed source:* An HTTP error, rate limit, or timeout leaves that source's `last_success_cursor` unchanged and marks the run as partial coverage rather than "no change."
  3. *Interrupted review:* Keeping `fetched_cursor` separate from `evaluated_cursor` ensures a crash mid-analysis re-evaluates the fetched change on the next run instead of silently dropping it.
  4. *Missing state:* If state is absent or corrupt, rebaseline and disclose the coverage gap rather than claiming a complete incremental review.
- This review authorizes **research and reports only**. It does not authorize code changes, dependency upgrades, installations, wallet activity, account creation, external messages, telemetry, or deployment. Implementation follows the repository's existing workflow (`AGENTS.md`) and explicit task authorization.
- Proposed new sources and integrations need a concrete user benefit and an ownership/source check before becoming recurring review scope. Keep the registry focused.
