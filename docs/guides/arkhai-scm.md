# Arkhai SCM in Cloak

Open **Work → Arkhai SCM**. This guide covers the native **Cloak 0.12.0 GPUI** workspace for macOS, Windows and Linux
and the **SCM v0.5.0** protocol. It describes the source build. Registry rollout and installed versions can differ.

**Sim applies to staged escrow only.** Negotiating, accepting an offer, settling a reservation, sharing contact details,
stopping a VM and publishing a listing all contact the selected service. Check its URL and terms before you act.

## Start in Market

1. Choose **Refresh** to read saved offers, agreements, wallet address and proposals locally. It creates no keys.
2. Choose **Create Ed25519 ID** to sign marketplace requests. You can negotiate and publish without a blockchain wallet.
   **Rotate ID** changes the identity a storefront sees. Finish any open agreements and export a backup before rotating.
3. For live escrow, select **Create Arkhai Wallet**. This wallet holds the signing key for Arkhai transactions.
   **Check Balances** shows ETH for gas, USDC and the USDC allowance for the selected escrow contract.
4. Export a new encrypted `.cloakvault` after creating keys. The export includes the Ed25519 identity and Arkhai wallet
   when present. Keep the backup and passphrase separate. Older exports do not change.
   Restore the vault before creating a new ID on a replacement device. Restore preserves an existing marketplace identity.
   Refresh and compare the identity and wallet address with your records.

**Private Cloud** connects directly over HTTPS. **Anon only** uses the managed Tor SOCKS5 endpoint for registry,
storefront and blockchain requests. If Tor is unavailable, reconnect it before retrying. Cloak will not switch to a direct
connection. Local-only and offline sessions still support saved records, local comparisons and simulated escrow.

## Find an offer

Enter a public HTTPS registry URL and choose **Add Registry**. Leave the field empty to add
[the default registry](https://registry.arkhai.io). You can save up to eight registries.
Choose **All**, **Compute** or **API Credits**, then **Fetch Live Listings**. Review any errors beside the results.
An HTTP 308 redirect can mean the hosted registry is still rolling out. Visit [Arkhai login](https://compute.arkhai.io/#login)
in a browser or add another SCM v0.5.0 HTTPS registry. The login page is not a registry endpoint.

- **Compute** covers 42 GPU models and CPU-only offers across VMs, bare metal and containers. Availability depends on the seller.
  **Stage Deal** appears for priced GPU offers that map to A100, H100, H200 or B200 terms.
- **Route Intent** compares compute options using the selected memory, hours and workload preferences.
  Paste quotes into **Compute quotes** and choose **Scrub & Extract** for a local comparison. An empty field uses examples.
- **API Credits** uses `api_credits.v1`. Choose 100, 1k or 10k and select **Buy Credits**. This starts a negotiation.
  If the listing omits the storefront, enter its HTTPS URL in the storefront field first.

## Negotiate, reserve and recover

Choose a settlement method the seller accepts. For compute, use the listing defaults or select a vCPU, RAM and disk preset
and the duration. Choose **Negotiate** on a storefront offer. The storefront field also accepts JSON with `storefront_url`,
`option_id`, `ssh_public_key` or `payer_account` when the seller supplies those details. Only enter public SSH keys.

In **Deals**, check the storefront, amount, resource and duration. **Accept** agrees to the terms. **Exit** leaves the negotiation.
Use **Settle** on an accepted agreement. The row shows the obligation or reservation reference when the service returns it.

- **Alkahest** uses USDC escrow. For settlement enter the matching escrow UID in Deals. Staging a GPU deal and negotiating
  a storefront agreement are separate actions. Verify the terms match before submitting the UID.
- **Fiat** uses `arkhai.payments.v1`. If required, enter `payer_account=your-account` in Market before negotiating.
  Check the storefront's payment terms and status.
- **Contact Intro** uses `contact-exchange.v1`. After an obligation appears, enter a handle, `key=value` or a small JSON object
  such as `{"contact":"@example"}`. **Start Intro** shares it with the storefront. **Read Contact** shows the reply for this session.
  **End & Delete PII** requests deletion and clears the local reveal. The other person may have kept a copy.
- For a **Recurring VM**, select **Started Period**, **Last Boundary** or **Stop** before negotiating.
  Confirm how the seller bills partial periods. **Stop VM** sends the agreed rule. Check **Lifecycle** for the resulting state.

If the first reply is lost, retry the same offer with the same selections to reuse the saved request ID.
After settlement, choose **Recover Status** before submitting another payment. It asks the storefront for the reservation or
credentials again. Recovery depends on what the service retains.

For API credits, choose **Save Key to Cloak Door** while the returned key is available. Cloak saves it in encrypted credentials
under the agreement's provider ID and reloads Door. Check the provider endpoint before use. Locking or changing privacy settings
clears unsaved keys and contact reveals. The journal stores neither raw bearer tokens nor exchanged contact details.

## Review an escrow

1. Choose **Sim** for a local rehearsal. For a real broadcast, select **Live** and the intended network before staging.
   Ethereum Mainnet uses real funds. Base Sepolia uses test funds. Base Mainnet is read-only here.
2. Select **Stage Deal**, then **Deals → Review & Lock**. Check the amount, wallet, deadline, network and contract.
   The ERC-7730 review shows the method, selector, calldata SHA-256 and fields for each step. A live lock can send
   a USDC approval followed by the escrow transaction. System confirmation authorizes the live action.
3. Paste the delivered machine's `nvidia-smi` CSV into **Hardware check** and select **Verify Hardware**.
   For example, enter `NVIDIA H200, 141 GiB, ECC Enabled`. Check the result against the order before releasing funds.
4. For an eligible live deal, paste the fulfillment UID from the seller and select **Release Escrow**.
   The UID is `0x` followed by 64 hexadecimal digits. Check both the escrow and fulfillment UIDs in **Approve & Release**.
   The pinned arbiter uses `arbitrate` for a trusted oracle or `confirm` for confirmation. A trivial arbiter has no release step.
   In a simulation, use **Settle Sim**.
5. After the reclaim deadline, choose **Reconcile** and review an eligible deal with **Review & Reclaim**.
   A live reclaim also requires system confirmation.

**Reconcile** updates local deadlines first and checks recorded pending transactions when connected.
Review confirmed, pending, reverted and failed checks. If only the USDC approval confirmed, review the lock again.
After an interruption, verify activity on the selected network before retrying, especially if Cloak has no transaction hash.
A lost reply does not cancel a broadcast.

## Sell capacity

Use **Sell** to compare the hourly price and escrow total with the 60% bounty margin warning.
**Stage Deal From Offer Terms** prepares a local deal for review. To advertise capacity, choose a domain, offering mode
and accepted settlement methods. Enter the target HTTPS URL and choose **Save Draft** to keep the listing locally.

**Publish to Registry** validates the listing before publishing. **Create on Storefront** uses the local capacity description
or the seller's `capacity_source` and `settlement_options` JSON. Re-enter any optional details when retrying.
Use the saved listing's **Pause**, **Resume** or **Close** controls to update the remote listing where supported.

## Agent access

Permission Center controls six MCP tools. See **Agents** to review or reject proposals. Approving a proposal stages a deal.
The agent tools cannot sign wallet transactions.

| Tool | Purpose |
| --- | --- |
| `cloak_arkhai_route_intent` | Compare compute options. |
| `cloak_arkhai_compare_quotes` | Scrub and rank quotes locally. |
| `cloak_arkhai_fetch_live_listings` | Search configured registries. |
| `cloak_arkhai_propose_deal` | Submit terms for owner review. |
| `cloak_arkhai_verify_hardware` | Check a supplied hardware report. |
| `cloak_arkhai_deal_status` | Read deal and proposal status. |

Remote agent access requires Private Cloud. Desktop Tor routing does not grant remote agent access.
