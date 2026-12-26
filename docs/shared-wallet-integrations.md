# Shared wallets across Cloak integrations

## Choose a payer

- In Antseed, choose **Choose payer** for USDC on Base. In OpenRouter, choose **Choose account** for credits on Tempo.
- Check the address, network and asset. Saving a choice affects future payments for that role. It leaves the draft and earlier receipts in place.
- To use the same public address in both apps, select it in each. Balances stay on their original networks. Reusing an address can link your activity across apps.
- Open **Wallets → Connected apps** to check which account each app uses. A missing connection needs an explicit choice.

## Check a payment after an interruption

1. Open **Wallets → Activity**. Unresolved payments appear ahead of recent history. Check the original payer, amount and recipient.
2. Open the original app and choose **Check status**. This checks evidence without sending another payment. Payment and credit delivery appear separately.
3. If Antseed offers **Resume payment**, review the original authorization before continuing. This action can send a payment. An expired authorization alone cannot settle the earlier payment.
4. For OpenRouter, use the original billing account. Without a purchase ID, Cloak can repeat the unpaid lookup for up to 24 hours from the first request. If the record needs help, keep the receipt and contact support before paying again.

## Recovery and access

Use **Wallets → Recovery** to check which addresses each backup covers. Back up separate roots independently.
Restoring addresses does not restore app permissions or payment history. Preserve the original profile while a payment is unresolved.
Local agents retain their existing, explicitly granted access. Changing a payer grants no signing permission.

## Coverage and proposed extensions

The first two rows describe the recovery flows in this development build. Live settlement and release coverage remain unverified.
The other 23 rows are proposals. Links identify the original code or documentation baseline in beta `bcbb4c4`.

## One account picker, several kinds of authority

- **Default experience.** Keep the current account for an existing app. For a new public payment, suggest the default account and show its full address, network and other uses before connecting. Offer another address or a separately backed-up wallet. Combining accounts in one view must never combine seeds. A fresh default affects future selections only.
- **Integration contract.** Extend the [account registry](../core/crates/cloak-core/src/shared_wallet.rs) with stable app and role IDs, supported networks, custody type, allowed operations, recovery instructions and a typed adapter. Store the selected account ID and reviewed address per role. Keep dedicated signers, viewing keys, external accounts and contract policies behind their existing adapters. Each app sees only its own connections.
- **Owner approval.** Show who pays, who receives, what becomes public, exact asset units, maximum cost, network, expiry and any future spending authority. Recheck the selection, grant, policy, quote and session before signing. Changing one invalidates review. Keep unresolved receipts with the original account across restart, disconnect and archive. A payment with an unknown outcome requires reconciliation.
- **Local agents.** The [shared agent interface](../core/crates/cloak-door/src/context_api/shared_wallet.rs) in this change covers explicitly shared Base addresses and unsigned Base USDC drafts. The table proposes separate, optional grants for additional operations. “Status” means a redacted state for the requested operation only. “Draft” means a structured request for owner review. Neither permits secret access, arbitrary signing, approval or submission. “None” adds no agent access. Preserve stricter existing limits and keep prior grants from expanding automatically.

## 1. Payments and work

Keep the provider’s existing payment journal. A new account connection must preserve any challenge, nonce, authorization and receipt already in flight.

| Priority and baseline | Proposed owner workflow | Agent ceiling | Acceptance test |
| --- | --- | --- | --- |
| 1. [Antseed x402](../core/crates/cloak-core/src/antseed_x402.rs) | Reopen a pending seller top-up from its receipt. Show the original Base USDC payer, seller and amount before retrying. | Top-up draft | Interrupt after signing and change the connected payer. Recovery uses the original authorization without a second nonce. |
| 2. [OpenRouter credits](../core/crates/cloak-core/src/openrouter_credits.rs) | Reconcile pending Tempo charges with purchased credits. Keep the management credential outside the draft. | Purchase draft and status | Lose the paid response. Resolve the purchase by its original reference without charging a new payer. |
| 3. [Relay](../core/crates/cloak-core/src/bridge.rs) | Select source and destination independently. Show fees and the public link between addresses. | Quote draft | Change the destination, asset decimals or source chain after quoting. Require a new quote and review. |
| 4. [Taskmarket](../core/crates/cloak-core/src/taskmarket.rs) | Retain the sealed worker wallet. Review the payout destination separately from fee payments. | Fee draft | Switch fee payer and reload. The withdrawal address stays unchanged and requires its own authorization to edit. |
| 5. [POIDH](../core/crates/cloak-core/src/poidh/tx.rs) | Display the dedicated claim account and pending withdrawals. Keep existing claims attached to their owner. | Read only | Change the default during review. Never sign the claim with a replacement account or allow MCP submission. |
| 6. [IMD](../core/crates/cloak-core/src/imd/wallet.rs) | Show the dedicated payer, token cap and Permit2 allowance together. Offer another payer only for a fresh operation. | Payment draft | Changing payer discards the old allowance check. A previous permit or approval cannot satisfy the new review. |

## 2. Private funds and recovery

Make these connections opt-in. Even a shared public funding address can link activities. Show the wallet’s recovery method, the data it covers and the independent records needed after restore. Keep private addresses, balances and scanning material out of general account discovery.

| Priority and baseline | Proposed owner workflow | Agent ceiling | Acceptance test |
| --- | --- | --- | --- |
| 7. [RAILGUN](../wallet/engine/src/keys.rs) | Label viewing-only imports separately from spend-capable wallets. Explain which backup restores each. | None | Restore a viewing key, connect a funded EVM account and verify private spending still fails. |
| 8. [Privacy Pools v2](../wallet/engine/src/privacy_pools_lifecycle.rs) | Show the pool account, public deposit signer and pending recovery records separately. Warn before a public exit. | None | Simulate a relayer timeout and restart. Recover the original operation without automatic self-relay or public exit. |
| 9. [Zcash](zcash-wallet.md) | Surface Testnet, the separate 24-word backup and scan birthday in recovery guidance. | None | Restore a test fixture at its birthday and rescan. Reject an EVM backup or wrong network. |
| 10. [SEAL](../core/crates/cloak-core/src/seal_exec.rs) | Distinguish the Sepolia gas signer, private account and [off-chain records](../core/crates/cloak-core/src/seal.rs). | None | Restore only the signer. Leave private recovery incomplete and preserve pending payments. |
| 11. [Zama](../core/crates/cloak-core/src/zama/signer.rs) | Keep Sepolia custody independent. Review the wrapper, delegate and expiry separately from token transfers. | Status | A changed delegate invalidates review. A transfer grant cannot authorize decryption. |
| 12. [Aztec and zk.money](../core/crates/cloak-core/src/aztec/mod.rs) | Separate public funding from private claims and bank-proof handoffs. Keep network restrictions. | Status | Reject handoffs from another session or network. No bank data or proof reaches an agent. |
| 13. [Monerium](../core/crates/cloak-core/src/monerium/mcp.rs) | Show which account will be linked to a bank identity. Require fresh owner review for linking and orders. | Redacted order draft | Replacing the EVM account never transfers a bank link. Generic wallet access reveals no IBAN or OAuth token. |
| 14. [Ledger and Trezor](../wallet/engine/src/hardware.rs) | Identify which device produced the challenge signature and explain subsequent software custody. | None | Verify the restored public identity. A different device address stops recovery before storage. |

## 3. External identities, contracts and earnings

Give users one place to see the responsible signer or payout destination. Only offer operations supported by the actual custodian.

| Priority and baseline | Proposed owner workflow | Agent ceiling | Acceptance test |
| --- | --- | --- | --- |
| 15. [Safe](../wallet/engine/src/safe_vault.rs) | Display the Safe address separately from the approving owner, threshold and guard policy. | Batch draft | Rotate an owner or change the guard after preparation. Re-read policy and reject the stale batch. |
| 16. [Coinbase CLI](../core/crates/cloak-core/src/coinbase_cli/mod.rs) | Identify the externally authenticated account before presenting a payment. Leave credentials with Coinbase. | Status | Sign out and change accounts mid-review. Block execution and keep both sessions out of wallet backups. |
| 17. [Antseed Colony](../core/crates/cloak-core/src/colony_runtime.rs) | Review the payout link separately from worker identity and [encryption keys](../core/crates/cloak-core/src/colony_e2e.rs). | Status | Rotate the destination. Existing worker identity and channel records remain readable. |
| 18. [SIWA](../core/crates/cloak-core/src/siwa_identity.rs) | Label the agent service identity and display its pairing separately from payment grants. | Pairing status | A paired agent with a service grant cannot access a payment address or draft a transfer through pairing alone. |
| 19. [Gnosis VPN](../core/crates/cloak-core/src/gnosis_vpn/protocol.rs) | Show the daemon-reported node and Safe before copying a funding destination. | Status | A changed node or stale daemon snapshot disables the prior funding instruction. |
| 20. [Darkbloom](../core/crates/cloak-core/src/darkbloom_mcp.rs) | Show settled host earnings separately from spendable on-chain funds. | Settlement status | Import the same earnings snapshot twice. No on-chain credit, new signer or duplicate earnings appear. |

## 4. Contract-specific reviews

Begin with unsigned previews. Keep private routes on their existing isolated keys. Leave contract execution disabled wherever exact effects cannot be independently checked.

| Priority and baseline | Proposed owner workflow | Agent ceiling | Acceptance test |
| --- | --- | --- | --- |
| 21. [CoW Protocol](../wallet/engine/src/real_rails.rs) | Show the single-use order signer, recipient, minimum return and expiry. | Order draft | Replaying an order cannot reuse its ephemeral signer for a different quote. |
| 22. [Across](../wallet/engine/src/real_rails.rs) | Review source, destination, selected SpokePool and expected receipt together. | Bridge draft | Tampering with the destination chain or recipient invalidates the prepared deposit. |
| 23. [zkAPI funding](../wallet/engine/src/phase3_swap_ai.rs) | Explain where private funding becomes public and retain the one-time activation account. | None | Restart between hops. A consumed quote stays spent and the default public account never substitutes for the activation key. |
| 24. [ENS](../wallet/engine/src/defi_modules.rs) | Preview the exact record change and warn when it links a public name to a fresh address. | Record draft | Change resolver or target after approval. No update proceeds without a fresh preview. |
| 25. [Morpho](../wallet/engine/src/defi_modules.rs) | Start with a vault deposit. Show the asset, spender, exact allowance, recipient and expected shares. | Deposit draft | A different vault, unlimited approval or unexpected receiver blocks the batch. |

## When to proceed

1. **Verify the need.** Follow the [integration review procedure](../INTEGRATIONS.md). Pin the upstream release and compare setup, repeat use and recovery against Cloak’s current code and UI. Drop a row if the existing flow already meets the test or if the proposed handoff saves no step and prevents no demonstrated mistake.
2. **Qualify one adapter at a time.** Start with offline fixtures for an old profile, multiple roots, a locked vault, duplicate requests, revoked grants, changed accounts and interrupted settlement. Verify that disconnect and restore preserve all original identities and never propagate agent permissions. Record platform and network evidence separately.
3. **Check scale before adding more routes.** Exercise 100 and 1,000 synthetic connections. Listing accounts must perform zero signing calls and zero provider requests. Switching a single connection must leave every other selection, pending receipt and grant unchanged. Defer an adapter if it needs implicit authority, weakens a privacy boundary or cannot recover from an ambiguous outcome.
