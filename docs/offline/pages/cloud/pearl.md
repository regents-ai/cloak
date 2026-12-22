# Pearl Inference

Prepaid USD Global, strict Enterprise EU, and HTTPS custom Pearl endpoints with dynamic GET /models, local JSON Schema validation, and honest prompt-storage disclosure.

> **Updated for Cloak 0.11.5 (Mac Stable & Beta · 0.11.5 Win/Linux Beta)**

**Pearl Inference Platform** (**Cloud AI → Pearl** in Cloak `0.11.0` Beta) connects prepaid USD Pearl Inference endpoints—**Global**, strict **Enterprise EU**, or explicit HTTPS custom enterprise hosts—through Cloak's local Privacy Shield, dynamic `GET /models` catalog, local bounded JSON Schema validation, safe tool-call approval gate, and localhost OpenAI-compatible broker without ever exposing `sk-prl-infapi-…` keys to coding agents.

> **Honest scope & retention boundary (`0.11.5` 3-OS Parity):**
> - **Strictly inference only:** Cloak's Pearl integration strictly excludes Pearl Protocol L1 PoUW blockchain, node operation, `$PRL` wallets, SPV clients, mining, and dedicated compute provisioning.
> - **Retention & privacy posture:** Direct cloud host (`servingHostOnly` plaintext access), persistent API key (`sk-prl-infapi-…`), no hardware TEE attestation (`verificationStatus: none`). Cloak cannot verify your Pearl account's `Store prompts` setting via API and always surfaces **`Store prompts: Unknown / user declared`** (check your setting at [platform.pearlresearch.ai ↗](https://platform.pearlresearch.ai) via confirmed browser link).
> - **Platform rollout & `0.11.5` upgrades:** Ships across macOS `0.11.5` Stable and Windows/Linux `0.11.5` Beta with native virtualized scrolling, inline filters, Action-Graph UX (zero pagination footers), hardened pre-await concurrency, and stricter EU/Global residency checks over shared Rust `cloak-core::pearl`, `cloak-door`, `app_platform::DOMAIN_REGISTRY` (`cloak_pearl_*`), FFI, CLI (`cloak pearl`), and cross-OS Tauri layers.

## Use Pearl in Cloud

In the 0.12 desktop update, open **Cloud → Pearl**. Your existing key, selected model, limits and receipts stay with the same profile. Older Work links open the Cloud page.

1. In **Connection**, save your Pearl API key. Choose Global, Enterprise EU or Custom HTTPS. Check the destination with **Verify Residency**. You can also set Tor routing and record your prompt storage preference.
2. In **Models**, choose **Refresh Models**, select a model and use **Open in Chat**. **Top Up Credits** opens Pearl’s dashboard after you confirm.
3. In **Playground**, try a prompt or check a JSON schema locally. **Preview Egress** shows what would leave your device. **Run** uses Pearl credits. Allowing a repair can use credits for one more request.
4. In **Spending & receipts**, set daily, session and per-request limits. Search receipts or filter by region, then choose **Inspect**. Clearing receipts or resetting the session leaves today’s total unchanged. The daily limit resets at midnight UTC.
5. In **Coding agents**, use **Wire** or **Unwire** for a detected app. Open **Connected Apps** to manage app access.

In Local only mode or a Strict Offline Session, choose **Open saved data** on the Pearl card. You can browse saved models, check JSON and inspect receipts. Requests and payments stay paused.

If live requests are unavailable, check the saved key, endpoint and Cloud mode. When Tor routing is on, start Tor before retrying. Cloak uses Pearl for inference. This page does not offer GPU hosting.

## Key Safeguards in Cloak's Pearl Integration

1. **Strict Regional Residency (Zero Silent EU → Global Fallback):**
   - **Global:** `https://inference.pearlresearch.ai/v1`
   - **Enterprise EU:** `https://inference-eu.pearlresearch.ai/v1`
   - **Enterprise Custom:** Explicit `https://` hosts only—Cloak rejects plaintext HTTP, URL userinfo, private/loopback IP literals, path traversal, and HTTP redirects immediately, and **never** falls back automatically from Enterprise EU to Global.
2. **Dynamic Model Catalog (`GET /models`):** Zero hardcoded model IDs. If an upstream model returns `404`, Cloak refreshes the catalog and stops until you pick another model rather than silently switching models.
3. **Prepaid USD Credits & Hard `402` Stop:** Funded directly at [platform.pearlresearch.ai](https://platform.pearlresearch.ai) (opened through `ExternalBrowserConfirmSheet`). On HTTP `402` (insufficient prepaid credit), Cloak stops immediately with zero auto-retry and zero cross-provider failover.
4. **Local JSON Schema Validation & Tool-Call Approval Gate:** Validate structured outputs locally against bounded JSON Schemas and review agent tool calls before execution, while routing OpenCode, Aider, Continue, Cline, or Claude Code through `127.0.0.1:8742` with your `sk-prl-infapi-…` key sealed in macOS Keychain.
5. **PolicyEpoch, Privacy Shield, Persistence & Tor Compliance:** Blocked immediately under `Local only`, `Anon only`, and **Strict Offline Session** (including automatic `offlineSessionEnforced` blocking in Pearl MCP); scans `systemPromptDraft` through Privacy Shield before send; persists `pearl_residency`, custom URL, and `pearl_tor` cleanly across `CloakConfig` and `CloudRouteSettings`; and when configured for Tor, requires an active bundled Tor circuit before sending.

## Setup & CLI Usage (`0.11.0` Beta)

1. Set **Connections** to **All modes** and confirm **Strict Offline Session** is off.
2. Open **Cloud AI → Pearl**, choose your region (**Global**, **Enterprise EU**, or **Enterprise Custom**), store your `sk-prl-infapi-…` key in Keychain, and click **Refresh Models**.
3. Use Pearl directly in **Chat**, wire coding agents via [Cloak Incognito](/docs/cloak/apps), or inspect from the CLI with `cloak pearl`.

## Try combining with…

- [Cloud AI Overview, Credits & Bridges](/docs/cloak/cloud) — compare Pearl alongside Cloak's 14 core cloud providers.
- [Connected Apps & Cloak Incognito](/docs/cloak/apps) — keep your Pearl API key out of local `.env` and IDE config files.
- [Private Data Mask & Guardrails](/docs/cloak/firewall) — run automatic secret blocking and PII redaction before prompts leave to Pearl.

<details class="docs-agent-details">
<summary>More Details</summary>

**Written for agents:**

- **Code paths & 6 MCP tools (`cloak_pearl_*`):** `core/crates/cloak-core/src/pearl/{mod.rs, catalog.rs, schema_tools.rs, mcp.rs}`, `core/crates/cloak-core/src/app_platform.rs` (`DOMAIN_REGISTRY`), `core/crates/cloak-door/src/providers/pearl.rs`, `core/crates/cloak-ffi/src/dispatch.rs` (`pearl.*`), `cloak pearl` CLI (`status`, `models`, `validate-json`, `receipts` with `--json`), macOS SwiftUI (`PearlStore.swift`, `PearlWorkspaceView.swift`). Read tools (`cloak_pearl_status`, `cloak_pearl_list_models`, `cloak_pearl_validate_json`, `cloak_pearl_check_tool_call`, `cloak_pearl_audit_receipts`) are local + remote-safe; `cloak_pearl_propose_run` is strictly local-only and blocked under Offline Session.
- **Endpoints & persistence:** `https://inference.pearlresearch.ai/v1` (Global), `https://inference-eu.pearlresearch.ai/v1` (Enterprise EU), explicit HTTPS Enterprise Custom (no HTTP, no userinfo, no private/loopback IPs, no redirects, zero EU-to-Global fallback). `pearl_residency`, custom URL, and `pearl_tor` persist in `CloakConfig` and `CloudRouteSettings`; `systemPromptDraft` scans through Privacy Shield and MCP enforces `offlineSessionEnforced` by blocking all calls when offline.
- **Mandatory honesty disclosures:** Always report `Store prompts: Unknown / user declared`; hard stop on HTTP `402` with zero cross-provider failover; excludes Pearl L1 blockchain, mining, SPV, and `$PRL` wallets; local JSON validation is badged `Validated by Cloak` (not upstream grammar enforcement); clicking Stop (`Esc`) aborts locally while upstream may settle tokens already generated.
- **Status:** Live on Cloak `0.11.0-1188` Mac Beta (`origin/beta`, Pearl v2); shared Rust core/door/CLI compile cross-platform while Windows/Linux UI follows macOS stabilization.

</details>
