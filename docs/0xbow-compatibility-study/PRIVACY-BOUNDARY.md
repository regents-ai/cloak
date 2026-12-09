# Privacy-Boundary & Regents Private-Receipt Specification

This document specifies **exactly what each component can observe** during a macOS Cloak Privacy Pools v2 (or experimental `leanPCS`) operation, and defines the mandatory isolation boundary between private payments, AI `TaskGrant` authority, and Regents' public settlement stream (`Regents.PaymentStream`).

---

## 1. Observer Visibility Matrix

| Actor / Boundary | Sees (By Design) | NEVER Sees (Enforced by Cloak Architecture) | Residual Metadata Risk |
| --- | --- | --- | --- |
| **Cloak Native Host (`cloak-wallet`, macOS Keychain, `0o600` `CSW2`)** | User mnemonic / EIP-712 derivation, note secrets, nullifiers, labels, `planSha256`, encrypted recovery rows | Plaintext unencrypted disk state; unverified circuit artifacts (`0o400` SHA-256 pinned) | Compromised host OS / root malware is outside desktop wallet threat model |
| **Sandboxed Proof Worker (`wallet/privacy-pools-worker`, `sandbox-exec` deny-net)** | Volatile RAM derived keys (`privateNullifyingKey`, `privateRevocableKey`, `viewingPrivateKey`), witness inputs during active op | Direct network/DNS/TCP (`probeDirectNetwork` blocked), persistent disk writes (`probeDiskWrite` blocked); evicted after 90s idle + zeroized on lock | Shares host memory protection domain while active; ephemeral worker lifetime minimizes window |
| **ASP Service (`api-v2.0xbow.io`)** | Bulk association-set fetches (`GET /association-set/leaves`), deposit ASP ciphertext on deposit | Per-label status lookups (`GET /labels/<hash>/status` is **hard-blocked** by `pp asp bulk-only`), client IP (routed via Tor `IsolateSOCKSAuth`) | Deposit timing / ciphertext size correlation if deposits are rare |
| **Relayer / Future EIP-8288 Builder-Aggregator** | Public proof & public signals (`stateRoot`, `keystoreRoot`, `aspRoot`, `nullifiers`, `outputCommitments`, `amountOut`, `context`), encrypted `NoteData`, fee commitment, submission timing | Private keys, note secrets, input value/label preimages, unsalted `witness_hash` (`assert_zero_witness_egress`), client IP (distinct Tor circuit per op) | Can correlate submission timing, claim batching, ciphertext lengths, and fee profiles across requests |
| **Merchant / Recipient** | Scoped payment request confirmation (`MerchantScopedRedacted`), encrypted `NoteData` addressed to recipient viewing key, on-chain commitment inclusion | Sender's note history, change-note value/secret, sender's full wallet balance, sender's `privateNullifyingKey` | Merchant knows invoice amount, product/action, and settlement timestamp |
| **Hosted AI Agent (`TaskGrant` caller)** | Scoped payment request outcome & redacted status (`ShieldedAuthorityScope`) | Mnemonic, `privateNullifyingKey`, `privateRevocableKey`, `viewingPrivateKey`, raw note witnesses, full shielded balance or history | Agent knows the scoped invoice it requested; bounded by `max_single_spend_atomic`, `remaining_budget_atomic`, merchant allowlist, and owner approval |
| **Public Telemetry / `Regents.PaymentStream`** | **Zero private-rail settlements** (strictly legacy public `x402`/`MPP` only) | Private tx hashes, private amounts, private timestamps, private product/action labels, truncated payer addresses for private rails | N/A once enforced fail-closed (see §2) |

---

## 2. Explicit Regents Private-Receipt Boundary (`Regents.PaymentStream`)

`Regents.PaymentStream` (`regents-ai/regents`: `platform/lib/regents/payment_stream.ex`) intentionally publishes public `x402` and `MPP` settlement facts to `/stake` and `/api/v1/status/payments/stream` (amounts, product/action labels, timestamps, transaction hashes, and truncated payer addresses). That behavior is appropriate for public `x402`/`MPP` settlements and is **not** a bug in the existing public feature.

However, **private-rail settlements (Privacy Pools v2, RAILGUN, Zcash, or future `leanPCS` private payments) MUST NEVER enter `Regents.PaymentStream`:**

- **Why address truncation is insufficient:** Publishing `{amount, timestamp, product/action, tx_hash}` on a public real-time feed allows trivial correlation against on-chain `PoolVault.Transacted` / `Withdrawn` events and destroys recipient/payer unlinkability even when `payer` is truncated to `0xabcd…1234` or omitted.
- **Cloak-side mechanical enforcement (`core/crates/cloak-core/src/task_grant.rs`):**
  - `ReceiptVisibilityPolicy` distinguishes `PublicStreamAllowed` (legacy public rails only), `PrivateLocalEncryptedOnly` (default), and `MerchantScopedRedacted`.
  - `may_emit_to_public_payment_stream(rail_is_private: bool, policy: ReceiptVisibilityPolicy) -> bool` returns `false` unconditionally whenever `rail_is_private == true`.
  - `ShieldedAuthorityScope::evaluate_spend` rejects any private spend requesting `ReceiptVisibilityPolicy::PublicStreamAllowed` with `private_receipt_public_stream_forbidden`.
- **Regents-side mechanical enforcement (companion PR in `regents-ai/regents`):**
  - `Regents.PaymentStream.record_live/1`, `build_event/1`, and telemetry handlers fail closed (`:ignored`) whenever `visibility` / `receipt_visibility` is private/shielded (`private_local_encrypted_only`, `merchant_scoped_redacted`, `private`, `shielded`) OR `rail` / `protocol` / `paid_with` identifies a private rail (`privacy_pools`, `privacy_pools_v2`, `railgun`, `zcash`, `lean_pcs`, `shielded`).

---

## 3. `TaskGrant` → Shielded Note Authority Contract

In `core/crates/cloak-core/src/task_grant.rs`, `TaskGrant` governs AI execution budgets, callers, hosts, and retention policies. Connecting `TaskGrant` to private payments introduces a separate, explicitly bounded struct (`ShieldedAuthorityScope`):

1. **No Custody Delegation to Agents:** Hosted agents can submit a `ShieldedSpendRequest` only; setting `requests_note_secret_or_witness = true` is rejected fail-closed (`note_secret_egress_forbidden`).
2. **Host Owner Confirmation:** When `requires_host_owner_approval = true`, macOS Cloak requires local owner authentication bound to the exact canonical `planSha256` before the sandboxed worker unlocks or proves.
3. **Scoped Caps & Allowlists:** Every spend checks `revoked_at`, `expires_at`, `asset_symbol`, `allowed_merchants`, `max_single_spend_atomic`, and `remaining_budget_atomic` before any witness is constructed.

---

## 4. Network-Privacy Coverage Across All 11 Request Classes

Cloak's Tor isolation policy (`wallet/engine/src/http.rs`, verified by `wallet/engine/tests/network_privacy_inventory.rs` and `wallet/engine/tests/lean_pcs_e2e.rs`) applies uniformly—with TLS session resumption disabled (`tls_resumption_disabled = true`) and fail-closed outage behavior (no silent fallback to direct clearnet)—across all 11 outbound request classes:

`rpc`, `quote`, `artifacts`, `poi`, `broadcast`, `aggregate`, `receipt_poll`, `recovery_scan`, `token_metadata`, `chainlink_oracle`, and `diagnostics`.

In addition, `wallet/lean-interop/src/clear_sign.rs::assert_zero_witness_egress` rejects any outbound wire envelope containing raw witness bytes or unsalted `Keccak256(witness)` digests (because a bare hash of a low-entropy witness is **not** a hiding commitment).
