# Shared wallet access for local agents

An owner can share one or more Base receive addresses with a registered local app. Start in **Wallets & Recovery**, select an account, then choose **Grant access**. Check the app and address in the confirmation. Each grant lasts 24 hours.

| Permission | What the app can do |
| --- | --- |
| Address only | List its shared account IDs, checksummed Base addresses, proposal permission and expiry |
| Allow proposals | Also save an unsigned Base USDC payment for the owner to inspect in **Proposals** |

A public address can link activity across services. Share a separate address when you want to keep uses apart. An app can keep information it already saw. **Permissions → Revoke** stops future access and clears that app's drafts for this account. Downgrading to **Address only** clears those drafts too.

## Calling the local tools

Use the connected app's existing local MCP transport while **Private** is unlocked. There is no app ID argument. The host uses the authenticated registration. The remote bridge, a caller label and ordinary draft permission cannot authorize these tools.

1. Call `cloak_wallet_list_accounts` with `{}`. The response contains `chainId: 8453`, `asset: "USDC"`, `canExecute: false` and `accounts`. Each entry has `accountId`, `address`, `canPropose` and `expiresAt`. Without a current grant the call is denied.
2. For an account with `canPropose: true`, call `cloak_wallet_propose_usdc` with the four fields below. Replace the example account and recipient, then generate a fresh UUID for the request. This example represents 1.25 USDC.

```json
{
  "accountId": "653ed06d-cca0-45fd-aadf-9c10a05e0799",
  "recipient": "0x1111111111111111111111111111111111111111",
  "amountMicroUsdc": "1250000",
  "requestId": "e5f94b97-e45b-471f-b79c-5fe12799672e"
}
```

The amount is a positive integer string in millionths of one USDC. The tool rejects decimals, duplicate fields, custom chains, contract calls, self-transfers, zero addresses and invalid mixed-case checksums. A successful response gives `proposalId`, `status: "draft_saved"`, `requiresOwnerReview: true` and `canExecute: false`. Reuse the same request ID and payload for a retry. Dismissal prevents a retry from reopening the same draft during its retention period. Each app can have up to 16 retained requests, including dismissals. Retention ends after 24 hours or when the grant expires, whichever comes first.

## Limits and recovery

These tools have no transfer, signing or approval operation. The owner can inspect or dismiss a draft. A real transfer would require a separate supported payment flow and its own owner review. The tools disclose no account labels, balances, viewing keys, seeds or signer material. Resolving addresses can open the host's encrypted credential store. Proposals and grants are sealed locally and excluded from shared-wallet backups.

Locking Private or pausing an app blocks calls. Archiving an account invalidates the grants and pending drafts for that account. Restoring the same address or account ID does not revive them. Other accounts keep their permissions. Rotating the app key, registering again or restoring on a fresh machine requires a new grant. Older shielded payment and Starfish tools retain their own authorization paths. A shared address grant confers no private-pool or Starfish access.
