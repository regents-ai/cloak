# Arkhai SCM

Open **Work → Arkhai SCM**. This page covers SCM v0.5.0 in the native **Cloak 0.12.0 GPUI** source build for
macOS, Windows and Linux.

**Sim covers escrow only.** Storefront agreements, payments, introductions and listing updates can have real effects.

## Start in Market

- **Refresh** reads local records. **Create Ed25519 ID** creates a marketplace identity independent of any wallet.
  Use this identity to negotiate and publish. Rotating it changes how sellers recognize you.
- **Create Arkhai Wallet** sets up a separate wallet for live escrow. **Check Balances** shows ETH for gas,
  USDC and the escrow allowance on the selected network.
- Export a new encrypted `.cloakvault` after creating the keys. It includes both when present. Restore it on the
  replacement device before creating an identity. Restore preserves an existing identity. Refresh to verify the address.
- **Private Cloud** uses direct HTTPS. **Anon only** requires managed Tor SOCKS5 for every registry, storefront
  and chain request. Restore Tor to resume. Offline, use saved records, quote comparison and simulated deals.

## Find compute or API credits

Use **Add Registry** to save up to eight SCM v0.5.0 HTTPS registries. Leave the field empty for
[the default registry](https://registry.arkhai.io). Choose a domain and **Fetch Live Listings**.
If the hosted registry returns HTTP 308 during rollout, try [Arkhai login](https://compute.arkhai.io/#login)
in a browser or enter a custom HTTPS registry URL.

**Compute** includes 42 GPU models, CPU-only machines, VMs, bare metal and containers. Paste offers in **Compute quotes**
and choose **Scrub & Extract** for a local comparison. Leave it empty to try samples. **Route Intent** compares compute options.

Choose a settlement method, resource size and hours. Select **Negotiate** on a compute offer.
For **API Credits** (`api_credits.v1`), choose 100, 1k or 10k and **Buy Credits**.
Enter the storefront HTTPS URL in Market if the listing omits it.

## Manage an agreement in Deals

Check the seller and negotiated terms. Choose **Accept** or **Exit**. **Settle** requests fulfillment of an accepted agreement.
Check the reservation and obligation references. After a lost initial reply, retry the same offer with the same selections.
After settlement, use **Recover Status** to request reservation details or credentials again before considering another payment.

- **Alkahest** uses USDC. Enter the matching escrow UID for settlement.
- **Fiat** (`arkhai.payments.v1`) accepts a payer account in Market before negotiation.
- **Contact Intro** (`contact-exchange.v1`) needs an obligation reference. Enter a handle, `key=value` or JSON in Deals.
  **Start Intro** shares it. **Read Contact** displays the reply temporarily. **End & Delete PII** requests deletion
  and clears the reveal. A recipient may have kept a copy.
- For a prepaid **Recurring VM**, choose **Started Period**, **Last Boundary** or **Stop** before negotiation.
  Check the seller's billing terms. **Stop VM** sends this rule. **Lifecycle** checks the result.
- When an API key arrives, choose **Save Key to Cloak Door** to store it in encrypted credentials and reload Door.
  Locking or changing privacy settings clears unsaved keys and contact reveals. Neither goes into the deal journal.

## Lock, release or reclaim USDC

1. Choose **Sim** for a local rehearsal. **Live** sends transactions on Ethereum Mainnet or Base Sepolia testnet.
   Base Mainnet is read-only. Select the network before choosing **Stage Deal** on an eligible GPU offer.
2. In **Deals → Review & Lock**, check the wallet, amount, deadline and ERC-7730 contract details for approval and lock.
   System confirmation authorizes a live broadcast.
3. Paste `nvidia-smi` CSV into **Hardware check** and select **Verify Hardware**. Check delivery before releasing funds.
4. For an eligible live escrow, enter the fulfillment UID, a `0x` prefix and 64 hexadecimal digits.
   Choose **Release Escrow** and check both UIDs and the arbiter before approving. The arbiter calls are
   `arbitrate` for a trusted oracle and `confirm` for confirmation. Use **Settle Sim** for a simulation.
5. **Reconcile** updates local deadlines and checks pending approval, lock, release and reclaim transactions when online.
   After expiry, select **Review & Reclaim** on an eligible deal. If a broadcast was interrupted, verify chain activity
   before retrying, even if no transaction hash appears.

## Publish in Sell

Check the offer calculator and 60% bounty margin warning. Choose a domain, mode and settlement options.
Enter an HTTPS target. **Save Draft** keeps the listing locally. **Publish to Registry** validates and publishes it.
**Create on Storefront** accepts optional capacity and terms JSON. Use **Pause**, **Resume** or **Close** on a published listing.

<details class="docs-agent-details">
<summary>Agent tools and approvals</summary>

Permission Center controls six MCP tools. **Agents** lets you review a proposed deal before staging it.
Agents cannot sign wallet transactions. Remote agent access requires Private Cloud.

- `cloak_arkhai_route_intent` compares compute options.
- `cloak_arkhai_compare_quotes` scrubs and ranks quotes.
- `cloak_arkhai_fetch_live_listings` searches configured registries.
- `cloak_arkhai_propose_deal` requests your review.
- `cloak_arkhai_verify_hardware` checks supplied hardware details.
- `cloak_arkhai_deal_status` reads deal and proposal status.

</details>
