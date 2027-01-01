# Regents Cloak — Living Threat Model

> **Status:** Public Beta software. Cloak has not yet undergone an independent third-party security audit. Review [SECURITY.md](SECURITY.md) and [docs/wallet-security.md](docs/wallet-security.md) before storing funds or trusting beta privacy rails.
> **Maintenance Rule:** This document is a living engineering artifact enforced by [`.github/workflows/security-review.yml`](.github/workflows/security-review.yml). Any PR modifying security-critical code, manifests, entitlements, signing/release scripts, or cryptographic pins must either update this file or include `Threat-Model: reviewed` (with a brief rationale) in the PR description or commit trailer.

---

## 1. System Scope & Protected Assets

Regents Cloak is a local-first AI privacy firewall, local inference manager, coding-agent gateway, secrets/SSH broker, and self-custodial payment/wallet desktop application spanning macOS (`app/`, `host/`), Windows & Linux (`windows/`), shared Rust core (`core/`, `agent-worker/`, `wallet/`), Go Cloak Mesh (`handoff/`), and an ephemeral NIC-less Linux microVM (`guest/`).

### High-Value Assets

| Asset | Storage & Ownership | Compromise Impact |
| :--- | :--- | :--- |
| **Operating & Private-Funds Wallet Keys** | Device-only OS Keychain / Data Protection Keychain (`KeychainStore.swift`), Windows DPAPI, Linux Freedesktop Secret Service (`oo7`), LUKS2 `payment-disk.img` (zkAPI), SQLCipher DB (Zcash) | Irreversible loss of funds (`USDC`, `USDC.e`, `ETH`, `ZEC`, `$OPG`) |
| **User Prompts, Conversations & Local Data** | ChaCha20-Poly1305 encrypted local stores (`ConversationStore`), owner-only (`0700`/`0600`, `.metadata_never_index`) Application Support folders, local SQLite FTS5 RAG index, local Voice Notes | Leakage of confidential source code, credentials, or personal data to cloud providers or third-party tools |
| **Credentials & SSH Identities** | User's 1Password vault (`op-remote`), SSH agent keys (`git-ssh-sign`, hostbound SSH), per-app Cloak Incognito bearer tokens (stored as SHA-256 hashes only), provider API keys | Unauthorized remote code execution, commit spoofing, or cloud billing abuse |
| **Code Execution & Host Filesystem** | Approved Local Folders, project workspaces, macOS host environment | Arbitrary file modification, secret exfiltration, or lateral movement by prompt-injected agents |
| **Release & Runtime Integrity Trust Roots** | Apple Developer ID (`367G3Z7G3J`), Sparkle Ed25519 (`SUPublicEDKey`), FIPS 204 `ML-DSA-65` (`RegentsPQReleasePublicKey`), SHA-256 manifests (`manifest.json`, `reference/models.json`, `reference/near-pins.json`, `reference/phala-pins.json`) | Supply-chain trojanization of updates, model weights, or on-demand runtime packs |

### Adversary Model

1. **Network & Infrastructure Adversaries:** Passive/active ISP or Wi-Fi attackers, Tor exit nodes, rogue DNS resolvers, compromised CDN/update mirrors, and harvest-now-decrypt-later TLS observers.
2. **Untrusted Model Providers & Gateways:** Cloud LLM APIs attempting to log prompts, correlate sessions across turns/wallets, return unverified/forged TEE quotes, or inject malicious tool calls in model output.
3. **Prompt-Injected Agents & Untrusted MCP Servers:** Local coding agents or third-party stdio/remote MCP servers attempting to read host secrets, exfiltrate credentials in tool arguments, smuggle secrets back in tool outputs, or execute unapproved file/wallet mutations.
4. **Malicious Browser Tabs & Local Unprivileged Processes:** Web pages attempting DNS rebinding or cross-origin requests to `127.0.0.1:8742`, or sibling local processes attempting to connect to owner-only control sockets or read Cloak storage.
5. **Out of Scope (Non-Goals):** Compromise of the host OS kernel, privileged root malware running as the user's UID with Full Disk Access, physical extraction from an unlocked Mac/PC, or side-channel attacks against upstream third-party hardware/curves beyond documented mitigations.

---

## 2. Trust Boundaries & Subsystem Controls

### 2.1 Global Security Profiles & Offline Session (`SecurityProfile.swift`, `core/crates/cloak-core/`)

Three instantaneously enforced profiles (**Local only**, **Anon only**, **All modes**) plus **Strict Offline Session** govern all UI flows, Cloak Incognito routes, Supervisor tasks, CLI commands, AppleScript, and Widgets:
- Downgrading to **Local only** or enabling **Strict Offline Session** unconditionally tears down active cloud/wallet sessions, cancels in-flight HTTP tasks, pauses Sparkle updates, and returns `HTTP 403 security_profile_blocked` on disallowed Cloak Incognito routes.
- Local Access (Mac snapshot, Approved Folders, Folder RAG, Calendar/Reminders/Contacts, Voice Notes) is wired exclusively into Local chat; cloud modes, Agent, and Cloak Incognito have zero code path to Local Access.
- Every network client routes through the domain's Tor/offline-aware transport rather than raw unguarded HTTP clients, and Private Funds enforces its own mandatory Tor policy independent of AI-token Tor settings.

### 2.2 Cloak Incognito Gateway (`127.0.0.1:8742`, `app/Sources/CloakDoor/`, `core/crates/cloak-door/`)

- **Threats:** Cross-site browser requests (CSRF/DNS rebinding), unbounded payload DoS, unauthorized local callers, spend runaway, corrupt ledger reset attacks, failover silently crossing from Local to Cloud.
- **Controls:**
  - Bound strictly to `127.0.0.1` (`acceptLocalOnly = true`), rejecting cross-site `Origin` and `Sec-Fetch-Site` browser headers.
  - Per-app bearer authentication (`cloak-<64 hex>`, only SHA-256 digest stored on disk).
  - Hard request bounds: `8 MiB` max HTTP body (`HTTP 413`), `4,096` max messages, `8 MiB` max rewritten transcript, `256`-byte max model ID.
  - Durable spend guardrails (`SpendGuard.swift`) separate accounting from clearable receipt history; corrupt spend ledgers are quarantined to `0600` `.corrupt-*.json` backups with allowance dropped to `$0` (`HTTP 503 spend_ledger_corrupted`) rather than resetting caps.
  - Backup provider failover (`SmartPrivateRouter.swift`) strictly respects `SecurityProfile` and never fails over from a Local primary route to a Cloud route.

### 2.3 Cloak Agent v1 & Execution Confinement (`agent-worker/`, `core/crates/cloak-agent-client/`, `core/crates/cloak-win-sandbox/`, `guest/`)

- **Threats:** Prompt injection causing unauthorized workspace writes, symlink traversal outside approved roots, approval replay or TOCTOU mutation between review and apply, runaway subprocesses escaping to network or host files.
- **Controls:**
  - Native structured tools (`agent-worker/`) and single-file diff staging (`core/crates/cloak-agent-client/src/patch.rs`) bind every mutating proposal to an exact-effect **`ApprovalBindingV3`** (`core/crates/cloak-core/src/approval_contract.rs`, `PersonalAgentHome.swift`).
  - Execution-time revalidation re-checks `ApprovalBindingV3`, grant generation (`PolicyEpoch`), target identity, and base file SHA-256 before atomic apply — rejecting stale or altered drafts.
  - OS-native process confinement: macOS Seatbelt (`sandbox-exec` / App Sandbox entitlements for local workers), Windows AppContainer (`core/crates/cloak-win-sandbox/`), and Linux `bubblewrap` + Landlock (`--unshare-user/ipc/pid/uts/cgroup --die-with-parent`).
  - **Local Agent Box (`guest/`):** Ephemeral NIC-less Linux microVM (`Virtualization.framework` / Hyper-V, zero virtual NIC) where the only egress is `vsock:9050` → host Tor (`IsolateSOCKSAuth`) and model inference routes back over `vsock:8742` → host Cloak Incognito, with zero access to macOS host files or the LUKS2 payment disk.

### 2.4 Private Data Mask (`PrivacyShield.swift`, `NeuralPIIDetector.swift`, `core/crates/cloak-core/src/privacy_shield.rs`, `taskmarket_disclosure.rs`)

- **Threats:** Accidental leakage of API keys, wallet seeds, mnemonics, JWTs, SSH private keys, or PII into cloud prompts, tool arguments, or external Taskmarket deliverables; alias rehydration sneaking secrets into agent tool execution; detector crashes silently letting raw data through.
- **Controls:**
  - Deterministic regex + entropy scanning combined with opt-in on-device NER (`NeuralPIIDetector.swift`, `NewmeanPII`, skipped on Local route) scans outbound messages, tool definitions, tool results, and deliverables before any cloud request or payment executes.
  - Reversible aliasing replaces detected PII and user-defined Private/Project Terms with deterministic placeholders and restores them in prose only — **structurally never rehydrating aliases inside `tool_calls` arguments**.
  - **Blocks on inspection error by default:** If Neural PII or the local prompt rewriter (`Qwen 3.5 9B`) errors, outbound sending is blocked unless the user explicitly opts into **Use basic checks**, which tags responses with `X-Cloak-Privacy-Mode: degraded-regex-only`.
  - Taskmarket deliverables pass through the 3-layer Two-Way Disclosure Firewall (`core/crates/cloak-core/src/taskmarket_disclosure.rs`).

### 2.5 MCP Privacy Proxy, Bridge & `app_platform` Tools (`MCPPrivacyProxy.swift`, `core/crates/cloak-core/src/mcp_firewall.rs`, `app_platform.rs`, `reference/mcp-authz-matrix.v1.json`)

- **Threats:** Untrusted local/remote MCP servers exfiltrating secrets via `tools/call`, returning poisoned or secret-laden tool outputs, invoking privileged write tools without consent, or drifting authorization boundaries across tools.
- **Controls:**
  - `cloak mcp-proxy` wraps stdio JSON-RPC 2.0 MCP servers: blocks secrets in outbound `tools/call` arguments (`-32001`), enforces `--read-only` / `--allow-tools` / `--deny-tools` (`-32002`), scrubs secrets from untrusted responses (blocking with `-32003` on error), and writes `0600` redacted JSONL audit logs (`mcp-audit.jsonl`).
  - `app_platform` MCP tools (`core/crates/cloak-core/src/app_platform.rs`) are governed by the single-source authorization matrix [`reference/mcp-authz-matrix.v1.json`](reference/mcp-authz-matrix.v1.json) checked on every build by `scripts/codegen_contracts.py --check`.
  - Cross-sphere actions route through Personal Agent Home proposals bound to `PolicyEpoch` and `ApprovalBindingV3` so no autonomous tool can bypass owner confirmation for state-changing or value-moving actions.

### 2.6 Secrets & SSH Broker (`SecretsBroker.swift`, `core/crates/cloak-core/src/secrets_broker.rs`)

- **Threats:** Compromised remote dev VMs or local agents harvesting 1Password credentials, signing unauthorized Git commits, or hijacking forwarded SSH agents across hosts.
- **Controls:**
  - Built on `nearai/op-broker` (MIT) with deny-by-default `policy.json`.
  - Every `op-remote` secret read, `git-ssh-sign` commit signature, OpenSSH 8.9+ hostbound timed SSH approval, and reverse SSH tunnel requires owner re-authentication (macOS Touch ID / `LAContext`, Windows Hello, or Linux `SO_PEERCRED` + Polkit/PAM).
  - Rotating audit logs record approval metadata without ever writing secret values.

### 2.7 Native Wallet-Signer & Private Funds (`wallet/`, `guest/sender/`, `app/Sources/CloakChat/`, `CloakEVMSigner.xpc`)

- **Threats:** Blind signing of malicious calldata, cross-chain address linkability, key extraction from compromised UI/renderer processes, stale oracle pricing, unauthorized spending by agents, or unrecoverable key loss.
- **Controls:**
  - **Per-rail key isolation:** Separate keys for Venice (`Base`), Boundless (`Tempo`), Surplus (`Base`), OpenGradient (`Base`), Arc (`Arc`), Taskmarket (`wallet.seal`), zkAPI (guest-only LUKS2 disk), Privacy Pools v2 (separate 12-word BIP-39 / hardware derivation), and Zcash Testnet (isolated 24-word ZIP-32 + separate SQLCipher DB key; Mainnet compile-time locked).
  - **Clear-signing & structured tx validation:** `wallet/engine/src/clear_sign.rs` (`ERC-7730` clear-signing), `wallet/engine/src/safe_vault.rs` (Safe v1.4.1 `execTransaction`), local ABI construction in `guest/sender/src/relay.rs` (never signs opaque arbitrary calldata from Relay API), per-feed Chainlink oracle heartbeats (`1h ETH/USD`, `24h USDC/USD`), and `SM-1`–`SM-7` anti-footgun guardrails.
  - **Owner authentication & memory hygiene:** macOS signing passes through `LAContext` (`OwnerAuth.authenticateForSigning`), `guest/sender` authenticates IPC via 256-bit `CLOAK_SENDER_AUTH_TOKEN` + peer UID checks and zeroizes keys, exported keys are zeroized with `memset_s`, and `.cloakvault` backups use PBKDF2-HMAC-SHA512 (600,000 rounds) + ChaCha20-Poly1305 with versioned AAD.
  - **Process isolation roadmap (`CloakEVMSigner.xpc`):** Isolating macOS EVM Keychain custody and Secure Enclave key wrapping into a dedicated bundled XPC service (`CloakEVMSigner.xpc`) with peer code-signing audit-token validation and policy-checked signing is tracked on `feat/xpc-evm-signer` (see branch integration status).
  - **Production exclusion gate:** `scripts/verify_prod_exclusion.py` enforces zero dev testchains, zero JS/Node proving bundles inside `Cloak.app`, and strict on-demand delivery for notarized runtime packs.
  - **BN254 cryptographic disclosure:** Per the Dec 6, 2026 Ethereum Foundation BN254 advisory, RAILGUN v2, Privacy Pools v2, and pinned zkAPI (`groth16_bn254`) remain marked `productionHardenedEligible: false` with autonomous live-chain private funding blocked.

#### Starfish Beta native wallet and proof preparation (0.12 source)

- **Native custody.** A malicious local process, input method, agent with desktop control or compromised upstream dependency could capture a root, alter a destination or retain a proof. The trusted computing base now includes the shared desktop process and the pinned Tacit Rust crates. Setup uses masked fields and the service loads the root only after owner verification. The application's OS-managed key store protects the root and reservation journal in a locked, profile-specific record. Missing secure storage blocks wallet setup. Memory clearing is best effort. Input widgets, the prover and dependency allocations can retain copies.
- **Backups and interruption.** A new wallet requires a separately saved and read-back verified encrypted root backup. A weak passphrase exposes the backup to offline guessing. Backups exclude local reservations. Verify pending activity before restoring. Approval authorizes the exact reviewed request against the scanned checkpoint. A spend is reserved before proving and publication of the output requires the same private session. A crash or cancellation may strand a reservation. Never retry blindly. No consent is inferred from an agent draft, a prior unlock or an imported scan report.
- **Native recovery.** Recovery needs a frozen checkpoint, explicit payout address and matching evidence. Evidence is supplied by the owner and is not independently verified against Ethereum. Binding remains external. The native export can contain note openings or spend authority. Choose a private encrypted directory, outside cloud sync and agent grants. A native spend proof and a separate Ziren block job share the prover lease.

- **Agent and desktop boundary.** A malicious agent can suggest a valid payment to the wrong person. Only a local app with its own `draft_starfish_tx` grant can save a structured proposal in Private Inbox. The schema rejects ambiguous amounts, extra fields, shortened recipients and agent-selected recovery destinations. A general draft, clipboard item or imported view remains untrusted. The grant confers no balance, key, proof, approval or execution access. Verify the complete payout address or Beta fingerprint independently. Private Inbox, clipboard managers and reports can retain payment details.
- **Network boundary.** The public history export uses the existing Tor-only Ethereum endpoints at ethereum-rpc.publicnode.com and eth.drpc.org. Both must agree on a finalized block, deployment reads and ordered Published logs. The worker checks the transferred digest, list commitments, state continuity, roots and wallet memos against the pinned Beta deployment. The endpoints can collude, lag, censor or correlate requests. Neither the digest nor a scan report proves consensus, ownership or settlement to another person. Cancellation discards the export and does not retry a payment.
- **Offline wallet boundary.** The optional terminal worker loads SHA-256-pinned Tacit JavaScript and WASM outside the desktop bundle. When using this optional worker, a 32-byte V2 root is entered on its local terminal. This separate route has no OS-backed custody or biometric attestation. A hostile host, runtime, debugging tool, terminal driver or same-user process can compromise this session. Use disposable test identities during review. Keep wallet files on an isolated encrypted volume with owner-only access. JavaScript memory may retain copies. A released spend proof is bearer authority. Never return it to an agent. Reservations reduce accidental reuse locally and cannot coordinate with another machine, prevent journal rollback or confirm chain inclusion.
- **Recovery and proving.** A forged freeze can induce disclosure of note openings. Verify the settled deployment, commitments, times and binding independently. The offline worker never exports bind keys. Human-approved emergency exit calls can make note details public. A separate Ziren block task uses the platform sandbox, a pinned host, bounded input, a local prover lease, owner verification and a single-use journal approval. Block inputs and intermediate proofs are sensitive and stay local. No host is authorized by the wallet SDK pins. Unsupported hosts, a missing binary pin or insufficient resources prevent proving. No signing, broadcast or automatic retry is enabled.

### 2.8 Software Update & Supply Chain (`Sparkle 2.9.6`, `SparklePQVerifier.swift`, `Updates.swift`, `app/build.sh`, `app/release.sh`, `RuntimePackManager.swift`)

- **Threats:** Compromised update mirror or CDN serving trojanized DMGs/deltas, Sparkle symlink traversal or XPC installer spoofing (addressed in Sparkle `2.9.5`/`2.9.6`), stripped or missing post-quantum release keys silently downgrading verification, tampered runtime packs or GGUF weights.
- **Controls:**
  - **Build & release signing:** Developer ID Application (`367G3Z7G3J`), hardened runtime, secure timestamps, Apple notarization + stapling for both `.app` and `.dmg`, Sparkle Ed25519 (`SUPublicEDKey`), and detached FIPS 204 `ML-DSA-65` signatures (`checksums.json.mldsa65.sig`, `SHA256SUMS.txt.mldsa65.sig`). Both `app/build.sh` and `app/release.sh` refuse to produce release artifacts if `pq_release_public_key` is absent (unless `CLOAK_ALLOW_UNSIGNED_PQ=1` is explicitly set for local dry-runs).
  - **Mandatory 3-stage ML-DSA-65 updater gate (`SparklePQVerifier.swift`, `Updates.swift`):** Non-dev builds unconditionally require a valid pinned `RegentsPQReleasePublicKey` in `Info.plist` and block updates at every stage if the key is missing or malformed:
    1. **Pre-download manifest check:** Validates enclosure URL strictly against `https://github.com/regents-ai/cloak/releases/download/<tag>/Regents-Cloak-<tag>.dmg`, restricts HTTP redirects to `github.com`, `objects.githubusercontent.com`, and `release-assets.githubusercontent.com`, enforces `256 KiB` sidecar cap, verifies `ML-DSA-65` signatures on `checksums.json` and `SHA256SUMS.txt`, and confirms tag/version/build/TeamID/delta consistency.
    2. **Post-download archive check:** Hashes the downloaded `.dmg` or `.delta` in Sparkle's `PersistentDownloads` cache against the `ML-DSA-65`-signed `SHA256SUMS.txt`.
    3. **Pre-install bundle check:** Verifies the staged `Cloak.app/Contents/MacOS/RegentsCloak` SHA-256, Apple `CDHash`, and Team ID (`367G3Z7G3J`) against the verified manifest.
  - **Runtime packs & weights:** On-demand runtime packs (`vmlx`, `linux_vm`, `anon_funds_ppv2`, `orbio_incognito`, `anon_funds_zcash`, `anon_funds_aztec`) and model weights are SHA-256-pinned in `manifest.json` / `reference/models.json` with `stalePin` detection.

### 2.9 Attested Cloud TEEs & Post-Quantum Transport (`guest/near/`, `rustls 0.23.49+` + `aws-lc-rs`, `host/Sources/CloakHost/Tor.swift`)

- **Threats:** Harvest-now-decrypt-later TLS interception, forged enclave quotes, MITM downgrade from hybrid PQ TLS to classical X25519, cross-conversation IP/circuit correlation.
- **Controls:**
  - **Hybrid PQ TLS 1.3 (`X25519MLKEM768`):** `guest/near/`, `guest/sender/`, `wallet/`, and `agent-worker/` use `rustls 0.23.49+` with `aws-lc-rs` (remediating TLS 1.3 handshake boundary, session debug leak, Brotli cert decompression DoS, and unauthenticated `ServerHello` key-exchange poisoning advisories). `guest/near/src/fetch.rs` explicitly verifies `TlsSession::is_hybrid_pqc()` when PQ transport is required.
  - **Hardware attestation & E2EE:** `cloak-near` independently verifies Intel TDX quotes (`dcap-qvl =0.7.1`) and Intel Trust Authority PS384 GPU JWTs against pinned measurements (`reference/near-pins.json`, `reference/phala-pins.json`), encrypts NEAR payloads end-to-end (`E2EE v4`: `X25519` + `HKDF-SHA256` + `XChaCha20-Poly1305`), and verifies Ed25519 response signatures/receipts.
  - **Tor isolation:** Bundled `tor 0.4.9.16` bound to an owner-only Unix SOCKS5 socket with `IsolateSOCKSAuth` and remote DNS gives each conversation, cover-traffic fetch, and Privacy Pools transaction an isolated circuit.

---

### Shared accounts and local agents

- The profile stores an encrypted account registry and a separate grant ledger. Each HD root has its own envelope bound to the wallet ID. The desktop requires owner presence to change connections, export a seed backup or issue grants. A corrupt registry blocks payer resolution. An explicit disconnect cannot select the next key. Existing provider credentials stay in place.
- A shared address can link activities. One compromised seed exposes every derived address. An encrypted backup includes the root and derivation range, excluding app permissions. Profile file rollback, a compromised unlocked host and native code in the trusted process remain risks. Keep independent backups and review token allowances separately.
- Local address and unsigned Base USDC grants expire in 24 hours. They are scoped to the connected app registration and current account generation. Cloak denies remote requests and blocks access when a grant is missing or an account is archived. Neither review nor dismissal signs, broadcasts or reserves funds. Provider payment policy and owner checks still apply independently.
- The fixed Tacit v2 identity signature is equivalent to a recovery secret for derived notes. It stays in native memory and never becomes an agent operation. An archive cannot invalidate a signature already obtained. Existing independent Starfish wallets and protocol-specific custody keep their separate recovery requirements.

### Visa CLI 5.1.2 & 0.12.0 Integration Boundaries

- **Visa CLI `@visa/cli@5.1.2` (`core/crates/cloak-core/src/visa/`):** Runtime package and entrypoint digests plus live JCS tool schemas (`status`, `connect`, `read`, `discover`, `act`, `pay`, `payment_cancel`) are pinned before execution. Campaign posting/management (`visa.post_campaign`, `visa.manage_campaign`), overdue reward settlement (`visa.settle_task`), and experimental one-time Visa card checkout (`visa.card_pay`) require `ApprovalBindingV3` live `PolicyEpochStore` revalidation, OS biometric owner confirmation, and strict public HTTPS destination validation. Ephemeral one-time card fields live strictly in memory with `Drop` zeroization and are never written to disk, logs, or MCP outputs.
- **Local runtime & PII hardening:** Managed `llama-server` spawns scrub inherited `LLAMA_ARG_*`/`LLAMA_*`/proxy/Hugging Face environment variables and bind `HF_HUB_OFFLINE=1`; vision image ingestion enforces `25 MiB` raw byte and `64 MiP` positive `int32` bounds before and after decode; managed `mlx-serve` workers bind a SHA-256 `provenance_digest` and tear down automatically on pack change or removal; cloud agent completions delegate strictly to `PrivacyShield::restore_completion_json` so PII aliases are never restored inside `tool_calls` arguments; tool-argument JSON parsing rejects duplicate keys and lossy `>64`-bit integer coercion.
- **Cloud provider & market preflight controls:** OpenLabs browser handoffs require `https://openlabs.bio.xyz` with strict URL validation; Phala rejects withdrawn Stable compose hashes and Rapid cross-channel app IDs while treating omitted `usage.cost` as unknown rather than `$0`; Antseed catches in-band HTTP-200 stream and buffered failures; Gray, Malibu, Orbio Gateway, Surplus ZDR, and Venice enforce live pre-dispatch offer, price, capability, and privacy-tier checks; Taskmarket requires `finish-upload` `checked` verification before submission and respects `/health` `swarmChainSwitches` and `indexerGapChecks`; Tempo MPP enforces strict atomic amount and route binding.

## 3. Formal Verification & Automated Security Gates

| Layer | Mechanism | Coverage |
| :--- | :--- | :--- |
| **Bounded Model Checking** | `formal/models/*.tla` (`50` TLA+ models, `233` TLC/Everystate configs) | Mode/sandbox isolation, `CloakDoor`, `SpendLedger`, `AgentHomeAuthority`, `PrivacyPoolsV2Lifecycle`, `EmergencyLockdownPropagation`, `ZcashWalletLifecycle`, Taskmarket/POIDH/Yukon/Orbio/OpenGradient flows |
| **Machine-Checked Proofs** | `formal/lean/CloakPPv2/*.lean` (`21` Lean 4 theorems, `0` `sorryAx`) | Nullifier monotonicity across verifier upgrades, BN254 1x2 split value conservation, binary carry gadget |
| **SMT Policy Checks** | `formal/policies/*.yaml` (`6` OpenShell Z3 checks) | Guest egress containment, L4 exfiltration, read-only filesystem enforcement |
| **Static & Supply-Chain CI** | `scripts/prepush_fast.sh`, `scripts/check_cloak_guards.py`, `.github/workflows/security-review.yml` | Capability/MCP authz drift, public copy hygiene, anti-LOC-gaming, security tripwires, threat-model drift check, `cargo audit`, advisory AI security review |

---

## 4. Residual Risks & External Dependencies

- **External local inference servers (`externalLoopbackUnverified`):** Loopback endpoints (`LM Studio`, `Ollama`, `Jan`, etc.) on `127.0.0.1` can still forward prompts remotely; Cloak marks them separately from managed local runtimes.
- **Tracked upstream dependency blockers:**
  - `windows/src-tauri/Cargo.lock` (`glib 0.18.5`): Required by Tauri v2's Linux GTK3 stack (`wry 0.57.4`, `tao 0.37.3`, `gtk 0.18.2`, `webkit2gtk 2.0.2`); `glib >= 0.20` is GTK4-only and not used on Windows builds.
  - `core/Cargo.lock` & `wallet/Cargo.lock` semver-major RustSec advisories tracked in `.github/workflows/security-review.yml`: `RUSTSEC-2026-0387` (`crypto-bigint 0.5.5` via `k256 0.13` / `alloy`, requires `>=0.7.6`), `RUSTSEC-2026-0459` (`libsqlite3-sys 0.30.1` via `rusqlite 0.32`, requires `>=0.39.0`), `RUSTSEC-2026-0293` (`ringbuf 0.4.8` via `librqbit 9.1`, requires `>=0.5.2`), `RUSTSEC-2026-0620` (`curve25519-dalek 4.1.3` AVX-512 via `ed25519-dalek 2.2`, requires `>=5.1.0`), and `RUSTSEC-2026-0344` (`ruzstd 0.5.0` via `wasmer 6.1`, requires `>=0.9.1`).
  - `lmstudio-plugin/package-lock.json` (`zod` via `@lmstudio/sdk@2.1.0`): Latest upstream `@lmstudio/sdk` pins `zod ^3.22.4` (no upstream v4 release yet).
  - `wallet/privacy-pools-worker` and `workers/orbio-incognito` (`elliptic <= 6.6.1`): Low-severity transitive advisory with no upstream patched version; both runtimes stay excluded from `Cloak.app` and execute inside isolated on-demand packs.

---

## 5. Update-on-Every-PR Rule

Whenever a pull request adds or changes files in any security-critical area:
- `core/`, `wallet/`, `agent-worker/`, `guest/`
- `app/Sources/CloakControl/`, `app/Sources/CloakDoor/`, `app/Sources/RegentsCloak/Updates.swift`
- `app/Package.swift`, `app/Package.resolved`, `app/Info.plist`, `*.entitlements`
- `app/build.sh`, `app/release.sh`, `app/publish.sh`, `scripts/release.sh`
- `reference/mcp-authz-matrix.v1.json`, `reference/near-pins.json`, `reference/phala-pins.json`

The author **must** either:
1. Update the affected section(s) of `THREAT_MODEL.md` in the same PR (new attack surfaces, trust-boundary changes, new external binaries/endpoints, or closed mitigations), **or**
2. Include `Threat-Model: reviewed` (plus a one-line explanation of why trust boundaries and mitigations are unchanged) in the PR description or a commit message trailer.
