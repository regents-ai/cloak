# POIDH Proof Bounties

Cloak 0.12.0 uses the same native GPUI workspace on macOS, Windows and Linux.
Open **Work → POIDH** for v3 bounties on Ethereum, Base and Arbitrum.

## Discover

Choose **Refresh Local** to read saved drafts, wallet status and transactions.
Choose **Fetch Live Feed** to load up to 50 matching bounties. Search by keyword,
filter by network, solo or multiplayer and claim activity, then sort by date, reward or zero claims.
Use **Check Account** to look up public activity for an address.

Select a listing and choose **Pin A**, then select another and choose **Compare B**.
Compare rewards, issuers, stages and requirements side by side.
Open either brief or the comparison in isolated local Chat. Cloak screens the public text and
opens an unsent draft without your personal AI profile, memory or project context.

Live lookups and transactions require **All modes** with **Strict Offline Session** off.
The feed control switches between Tor and direct HTTPS. A quote verified over Tor still needs Tor to sign.

## Inspect

Select **Inspect On-Chain** or paste a link such as `poidh.xyz/base/bounty/1271` and choose **Inspect Link**.
Check the issuer, reward, stage, participants and voting deadline. Resolve any mismatch before proceeding.
**Load Detail & Claims** reads claims in groups of ten. Choose **Load Proof Media** to fetch an individual preview.
Media links come from the index. A chain check does not verify what an image depicts.

**Check Proof File…** works locally. It checks for secrets and private terms and strips supported metadata,
including EXIF. Review any blockers and check the visible content yourself.
**Save Scrubbed Copy…** checks that the original is unchanged and writes an owner-only copy
(`0600` on Unix). Pick a new filename.

To publish, configure Pinata or local Kubo in **Wallet**, then enter the claim title and description.
**Pin Scrubbed Proof to IPFS** makes the scrubbed file and claim text public. Copies can persist indefinitely.
Local Kubo publishes outside Tor. Cloak fills in the claim URL with the resulting metadata URI.

Prepare a claim, join an open bounty, accept a claim, start or resolve a vote, vote, withdraw a contribution,
cancel a bounty or claim a cancelled bounty refund. The contract checks which actions your address can take.

## Create

Choose a network and **Solo** or **Open (Multiplayer)**. Enter the requirements and ETH reward.
Cloak shows the exact wei amount and, when available, a USD estimate.
Save, reload, update or delete private drafts locally without a network connection.
**Prepare On-Chain Bounty Tx** opens an unsigned quote for review.

## Wallet

Create a dedicated POIDH externally owned account (EOA) or import its private key.
To back it up, choose **Reveal Recovery Key (Owner Presence)** and confirm with your operating system.
Copy the key to secure storage. Cloak clears its copy from the clipboard after 30 seconds if still present.
Choose **Hide & Wipe** when finished.

**Check Balances & ETH/USD** shows balances and pull payments on all three chains.
Look up pending withdrawals for any address. **Prepare Withdraw** pays the dedicated wallet's available credit.

### Review and recovery

Choose **Review & Sign** in the operations queue. Check the action, network, contract, value and maximum fee
in the ApprovalBindingV3 drawer. Acknowledge the details and choose **Approve & Sign (V3)**.
Cloak requests fresh OS owner presence before signing and broadcasting. Decline removes an unsigned proposal.
Dismiss expired quotes or proposals affected by a policy change and prepare a new one.

After an interruption, refresh local operations and choose **Reconcile Pending Ops** before trying again.
Reconciliation checks receipts without resending. A submitted transaction can still revert.

### Fund Private Funds over Tor

Step 1 sends Base ETH to your Private Funds staging address. Verify the full address and amount,
acknowledge the irreversible transfer and authorize it with fresh OS owner presence.
Tor is required. The transfer is public on Base. Complete shielding separately in Private Funds.

## Agent tools

Agents can read or propose. They cannot sign or broadcast through these tools.

| MCP tool | What it does |
| --- | --- |
| `cloak_poidh_status` | Check networks, wallet readiness and pending operations |
| `cloak_poidh_list_bounties` | Filter live listings |
| `cloak_poidh_verify_bounty` | Check a bounty against its v3 contract |
| `cloak_poidh_list_claims` | Read claims and indexed links |
| `cloak_poidh_account_summary` | Look up public account activity |
| `cloak_poidh_pending_withdrawals` | Read pull-payment credit |
| `cloak_poidh_preflight_proof` | Validate a URL or check a local file without uploading it |
| `cloak_poidh_propose_tx` | Prepare an unsigned transaction for owner review |
