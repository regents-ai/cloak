# Shared wallets in Cloak 0.12.x

Open **Cloud → Wallets** to see **Wallets & Recovery**. You can use an existing EVM account immediately. Cloak leaves each app on its current account until you approve a change. Using the same public address across apps can link their activity.

Boundless uses the selected account for both Base and Tempo. Changing it ends the previous spending session.
A queued request that loses its payer needs a fresh review. If you already signed a payment, check its receipt before retrying.
Using one address across services can link activity. Each network keeps its own balance.

## Choose what to share

- **Connect an app** to a specific address. Approve the app and account in the owner prompt. Disconnecting it leaves that payment slot empty. A change does not move funds, clear debts or revoke existing on-chain permissions.
- **Change the default** to suggest another account for future connections. Existing connections stay pinned. OpenRouter credits and each Antseed payer option are independent of the original cloud provider.
- **Get another address** from a shared seed when you want a separate public address under the same backup. The addresses share the same recovery secret. Create an updated backup to capture how many addresses to restore.
- **Start fresh** by creating a new wallet and saving its encrypted backup. Select it as the default, then reconnect the apps you want. Archive an old address to disconnect it and retire agent permissions. Unarchiving does not restore access.
- **Import another seed** as a separate wallet. Use English BIP39 words without an extra BIP39 passphrase. Cloak derives Ethereum addresses in order at `m/44'/60'/0'/0/i`. A phrase import starts with address zero. Add more addresses to reach a later index. Compare with a known address before receiving funds.
- **Give a local agent access** to a specific account for 24 hours. [Permissions and examples](shared-wallet-agent-access.md) cover address reads and unsigned Base USDC proposals. Approving a connection to an app does not grant a local agent access.

## Recovery

| Key or data | What to keep | What recovery does |
| --- | --- | --- |
| Existing provider key | Original encrypted `.cloakvault` and password | Restores the legacy entries included in that export. Existing duplicate accounts keep their original IDs and ordering during normal use. |
| Shared EVM seed | One `.cloakseed` per seed plus the backup password, stored separately | Restores the root and its saved address range with fresh local IDs. No app connections, grants or drafts transfer. |
| Starfish | Separate `.cloakstar` backup and password | Restores that Starfish wallet. For the EVM setup path, see [Tacit identity and recovery](tacit.md) before relying on a repeat signature. |
| Private funds, worker keys and protocol identities | Original protocol-specific backups, recovery records and scan information | Follow that integration’s recovery procedure. They are never merged into a public EVM seed. |

There is no automatic sweep. Keep backups of old wallets until you have independently verified recovery and accounted for balances, pending operations and future receipts. Importing one backup does not restore every wallet. A forgotten backup password cannot be recovered by Cloak.

## Adding an integration

Use a stable, allowlisted payment role in [the account registry](../core/crates/cloak-core/src/shared_wallet.rs). Use a separate role per independent payer. The compatibility mapping names the old provider kind only when an app already used that signer. Avoid giving a new app an implicit payer. Resolve the approved account at use, bind the reviewed address to the final action and preserve the app’s original spending policy and receipt checks. Keep dedicated contracts, worker identities and private viewing keys in their original subsystem.

The account list is public metadata within an unlocked owner session. A registered agent sees only its granted subset. Native adapters are trusted code in the desktop process. Adding a role must not expose signing material to a pack request, the UI or MCP. See the [25 follow-up workflows and acceptance tests](shared-wallet-integrations.md).
