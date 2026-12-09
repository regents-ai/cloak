# Privacy-Boundary & Follow-On Regents Receipt Policy

This document specifies **what each component observes** during a macOS Cloak Privacy Pools v2 (or experimental `leanPCS`) operation, and records the follow-on receipt-isolation work between Cloak's private rails, AI `TaskGrant` policy definitions, and Regents' public settlement stream (`Regents.PaymentStream`).

> **Scope Note:** Sections 1 and 4 describe Cloak's local wallet boundary. Sections 2 and 3 describe follow-on Regents platform integration work (kept separate from the core 0xbow compatibility baseline).

---

## 1. Observer Visibility Matrix

| Actor / Boundary | Sees (By Design) | Excluded by Cloak Wallet Architecture | Residual Metadata Risk |
| --- | --- | --- | --- |
| **Cloak Native Host (`cloak-wallet`, macOS Keychain, `0o600` `CSW2`)** | User mnemonic / EIP-712 derivation, note secrets, nullifiers, labels, `planSha256`, encrypted recovery rows | Plaintext unencrypted disk state; unverified circuit artifacts (`0o400` SHA-256 pinned) | Compromised host OS / root malware is outside desktop wallet threat model |
| **Sandboxed Proof Worker (`wallet/privacy-pools-worker`, `sandbox-exec` deny-net)** | Volatile RAM derived keys (`privateNullifyingKey`, `privateRevocableKey`, `viewingPrivateKey`), witness inputs during active op | Direct network/DNS/TCP (`probeDirectNetwork` blocked), persistent disk writes (`probeDiskWrite` blocked); evicted after 90s idle + zeroized on lock | Shares host memory protection domain while active; ephemeral worker lifetime minimizes window |
| **ASP Service (`api-v2.0xbow.io`)** | Bulk association-set fetches (`GET /association-set/leaves`), deposit ASP ciphertext on deposit | Per-label status lookups (`GET /labels/<hash>/status` blocked by `pp asp bulk-only`), client IP (routed via Tor `IsolateSOCKSAuth`) | Deposit timing / ciphertext size correlation if deposits are rare |
| **Relayer / Future EIP-8288 Builder-Aggregator** | Public proof & public signals (`stateRoot`, `keystoreRoot`, `aspRoot`, `nullifiers`, `outputCommitments`, `amountOut`, `context`), encrypted `NoteData`, fee commitment, submission timing | Private keys, note secrets, input value/label preimages, unsalted `witness_hash` (`assert_zero_witness_egress`), client IP (distinct Tor circuit per op) | Can correlate submission timing, claim batching, ciphertext lengths, and fee profiles across requests |
| **Merchant / Recipient** | Scoped payment confirmation (`MerchantScopedRedacted`), encrypted `NoteData` addressed to recipient viewing key, on-chain commitment inclusion | Sender's note history, change-note value/secret, sender's full wallet balance, sender's `privateNullifyingKey` | Merchant knows invoice amount, product/action, and settlement timestamp |
| **Hosted AI Agent (`TaskGrant` caller)** | Scoped payment policy decision & redacted status | Mnemonic, `privateNullifyingKey`, `privateRevocableKey`, `viewingPrivateKey`, raw note witnesses, full shielded balance or history | Agent knows the scoped invoice it requested |
| **Public Telemetry / `Regents.PaymentStream`** | Allowlisted public `x402`/`MPP` settlements only | Private-rail tx hashes, amounts, timestamps, action labels, and truncated payer addresses | Depends on completing & merging follow-on default-deny guard (see §2) |

---

## 2. Follow-On Regents Private-Receipt Boundary (`Regents.PaymentStream`)

`Regents.PaymentStream` (`regents-ai/regents`: `platform/lib/regents/payment_stream.ex`) intentionally publishes public `x402` and `MPP` settlement facts to `/stake` and `/api/v1/status/payments/stream`. That behavior is appropriate for public `x402`/`MPP` settlements and is **not** a bug in the existing public feature.

For future private rails, **address truncation alone is insufficient**: publishing `{amount, timestamp, product/action, tx_hash}` on a public real-time feed allows correlation against on-chain `PoolVault` events even when `payer` is truncated or omitted.

**Current implementation status (honest boundary):**
- **Cloak (`core/crates/cloak-core/src/task_grant.rs`):** Defines `ReceiptVisibilityPolicy` (`PublicStreamAllowed`, default `PrivateLocalEncryptedOnly`, `MerchantScopedRedacted`), `may_emit_to_public_payment_stream(rail_is_private, policy)`, and `ShieldedAuthorityScope::evaluate_spend`.
- **Regents companion PR ([`regents-ai/regents#23`](https://github.com/regents-ai/regents/pull/23), open / not yet deployed to production):** Converts `Regents.PaymentStream.public_stream_eligible?/1` to a **default-deny allowlist** requiring affirmative public visibility (`public`, `public_stream_allowed`, `public_settlement_stream`), zero private flags/tokens, and an allowlisted public `rail` (`base_x402`, `tempo_mpp`, `arc_mpp`, `arc_x402`, `arc_usdc`) and `protocol` (`x402`, `mpp`). Legacy public x402/MPP telemetry producers and database readers opt in explicitly via `normalize_legacy_public_attrs/3` and strict network/reference classifiers, with unit tests covering both live telemetry and DB-backed feed reconstruction. End-to-end production deployment and full DB-backed integration coverage remain follow-on work once PR #23 is merged.

---

## 3. Follow-On `TaskGrant` → Shielded Authority Policy (`ShieldedAuthorityScope`)

In `core/crates/cloak-core/src/task_grant.rs`, `ShieldedAuthorityScope` models bounded policy rules connecting an AI `TaskGrant` to a private payment request:

- Rejects `requests_note_secret_or_witness = true` (`note_secret_egress_forbidden`).
- Rejects `ReceiptVisibilityPolicy::PublicStreamAllowed` on private rails (`private_receipt_public_stream_forbidden`).
- Checks caller-supplied `revoked_at`, `expires_at`, `asset_symbol`, `allowed_merchants`, `max_single_spend_atomic`, `remaining_budget_atomic`, and `host_owner_approved`.

> **Explicit Implementation Boundary:** `ShieldedAuthorityScope::evaluate_spend` is currently a **stateless policy evaluator**. Atomic budget reservation/decrement and cryptographic authentication of host-owner approval against a canonical `planSha256` belong in the planned payment-execution ledger integration rather than in `evaluate_spend` itself.

---

## 4. Network-Privacy Coverage Across All 11 Request Classes

Cloak's Tor isolation policy (`wallet/engine/src/http.rs`, tested by `wallet/engine/tests/network_privacy_inventory.rs` and `wallet/engine/tests/lean_pcs_e2e.rs`) applies uniformly—with TLS session resumption disabled (`tls_resumption_disabled = true`) and fail-closed outage behavior (no silent clearnet fallback)—across all 11 outbound request classes:

`rpc`, `quote`, `artifacts`, `poi`, `broadcast`, `aggregate`, `receipt_poll`, `recovery_scan`, `token_metadata`, `chainlink_oracle`, and `diagnostics`.

In addition, `wallet/lean-interop/src/clear_sign.rs::assert_zero_witness_egress` rejects any outbound wire envelope containing raw witness bytes or unsalted `Keccak256(witness)` digests.
