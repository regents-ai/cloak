//! Host-only wallet administration. The GUI gets metadata, never the root.
//! Each command consumes fresh owner presence and revalidates the reviewed snapshot.
use crate::service::DesktopService;
use cloak_core::shared_wallet::{self, Account, Change, Connection};
use cloak_core::wallet_access::{Access, AgentGrant, PaymentDraft, WalletAccess};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use uuid::Uuid;
use zeroize::Zeroize;

mod activity;
pub use activity::ActivityRow;

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub revision: u64,
    pub accounts: Vec<Account>,
    pub connections: Vec<Connection>,
    pub preferred_antseed: Option<String>,
    pub activity: Vec<ActivityRow>,
    pub activity_issues: Vec<String>,
    pub agents: Vec<(Uuid, String)>,
    registrations: std::collections::BTreeMap<Uuid, [u8; 32]>,
    pub grants: Vec<AgentGrant>,
    pub pending: Vec<PaymentDraft>,
}

pub enum Action {
    Create {
        label: String,
        path: PathBuf,
        passphrase: String,
    },
    Import {
        label: String,
        phrase: String,
    },
    Restore {
        path: PathBuf,
        passphrase: String,
    },
    Backup {
        wallet_id: Uuid,
        path: PathBuf,
        passphrase: String,
    },
    NewAddress {
        wallet_id: Uuid,
    },
    Default {
        account_id: Uuid,
    },
    Archive {
        account_id: Uuid,
    },
    Unarchive {
        account_id: Uuid,
    },
    Connect {
        app: String,
        account_id: Uuid,
    },
    AntseedPayer {
        app: String,
        account_id: Uuid,
        reconnect: bool,
    },
    Disconnect {
        app: String,
    },
    Grant {
        app_id: Uuid,
        account_id: Uuid,
        access: Access,
    },
    Revoke {
        app_id: Uuid,
        account_id: Uuid,
    },
    Dismiss {
        id: Uuid,
    },
}
impl Drop for Action {
    fn drop(&mut self) {
        match self {
            Self::Create { passphrase, .. }
            | Self::Restore { passphrase, .. }
            | Self::Backup { passphrase, .. } => passphrase.zeroize(),
            Self::Import { phrase, .. } => phrase.zeroize(),
            _ => {}
        }
    }
}
const STALE: &str = "Wallet or app settings changed. Refresh Wallets and try again.";
impl Action {
    fn reason(&self, s: &Snapshot) -> Result<String, String> {
        let address = |id: &Uuid| {
            s.accounts
                .iter()
                .find(|a| a.id == *id)
                .map(|a| a.address.as_str())
                .ok_or(STALE)
        };
        let provider = |app: &str| {
            s.connections
                .iter()
                .find(|a| a.app == app)
                .map(|a| a.label.as_str())
                .ok_or(STALE)
        };
        Ok(match self {
            Self::Create { .. } => "Create a wallet and verify its encrypted backup".into(),
            Self::Import { .. } => "Add an independent wallet from recovery words".into(),
            Self::Restore { .. } => {
                "Restore a shared wallet without replacing existing accounts".into()
            }
            Self::Backup { .. } => {
                "Save an encrypted backup of this wallet and its addresses".into()
            }
            Self::NewAddress { .. } => "Derive the next Ethereum address for this wallet".into(),
            Self::Default { account_id } => {
                format!("Prefer {} for new connections", address(account_id)?)
            }
            Self::Archive { account_id } => format!(
                "Archive {} and revoke its connections and grants",
                address(account_id)?
            ),
            Self::Unarchive { account_id } => format!(
                "Restore {} without reactivating access",
                address(account_id)?
            ),
            Self::Connect { app, account_id } if app == "arc" => {
                format!("Use {} for Arc bridge quotes", address(account_id)?)
            }
            Self::Connect { app, account_id } => format!(
                "Use {} for {} payments",
                address(account_id)?,
                provider(app)?
            ),
            Self::AntseedPayer {
                app,
                account_id,
                reconnect,
            } => {
                let role = s
                    .connections
                    .iter()
                    .find(|c| c.app == *app && shared_wallet::is_antseed(app))
                    .ok_or(STALE)?;
                let next = address(account_id)?;
                if *reconnect {
                    let prior = role
                        .account_id
                        .as_ref()
                        .map(address)
                        .transpose()?
                        .unwrap_or("No active account");
                    format!(
                        "Change {} from {prior} to {next} for future USDC top-ups on Base",
                        role.label
                    )
                } else {
                    if role.account_id != Some(*account_id) {
                        return Err(STALE.into());
                    }
                    format!("Use {next} for future Antseed USDC top-ups on Base")
                }
            }
            Self::Disconnect { app } => format!("Disconnect the wallet from {}", provider(app)?),
            Self::Grant {
                app_id,
                account_id,
                access,
            } => {
                let agent = &s.agents.iter().find(|(id, _)| id == app_id).ok_or(STALE)?.1;
                let scope = match access {
                    Access::Receive => "read the address",
                    Access::Propose => "read the address and draft Base USDC payments",
                };
                format!(
                    "Allow {agent} to {scope} for {} for 24 hours",
                    address(account_id)?
                )
            }
            Self::Revoke { .. } => "Revoke wallet access and cancel pending drafts".into(),
            Self::Dismiss { .. } => "Dismiss this payment draft without sending funds".into(),
        })
    }
}

fn registration(row: &cloak_core::state::ConnectedAppRecord) -> [u8; 32] {
    Sha256::new()
        .chain_update(row.id.as_bytes())
        .chain_update(row.added_at.to_rfc3339())
        .chain_update(row.key_sha256_hex.as_bytes())
        .chain_update(row.name.as_bytes())
        .finalize()
        .into()
}

impl DesktopService {
    fn shared_session(&self) -> Result<(u64, u64), String> {
        let g = self.lock_inner();
        if g.meta.locked || g.fixture_mode || g.has_external_readonly_host() {
            return Err("Unlock a writable Cloak profile to manage wallets.".into());
        }
        Ok((g.meta.service_generation, g.meta.policy_epoch))
    }

    pub(crate) fn prepare_wallet_accounts(&self) {
        let Ok(session) = self.shared_session() else {
            return;
        };
        let dir = self.data_dir();
        let result = shared_wallet::prepare_on_unlock(&dir, || {
            (self.shared_session()? == session)
                .then_some(())
                .ok_or_else(|| STALE.to_owned())
        });
        if self.shared_session().ok() != Some(session) {
            return;
        }
        // The first writable unlock may follow a locked startup. Subsequent unlocks
        // must not treat an in-progress purchase in this session as interrupted.
        let recovery = self.lock_inner().wallet_recovery.clone();
        recovery.call_once(|| {
            if cloak_core::antseed_x402::reconcile_antseed_local(&dir).is_err() {
                eprintln!("Antseed payment history needs attention.");
            }
            if self.reconcile_openrouter_on_startup().is_err() {
                eprintln!("OpenRouter payment history needs attention.");
            }
        });
        if result.is_err() {
            eprintln!(
                "Could not refresh wallet account metadata. Existing connections were preserved."
            );
        }
    }

    fn read_wallets(&self) -> Result<(Snapshot, u64), String> {
        let session = self.shared_session()?;
        let dir = self.data_dir();
        let view = shared_wallet::public_snapshot(&dir)?;
        let (activity, activity_issues) = activity::read(&dir);
        let access = WalletAccess::at(&dir);
        let (grants, pending) = access.owner_snapshot()?;
        let (apps, err) = self.connected_app_rules();
        let mut agents = Vec::new();
        let mut registrations = std::collections::BTreeMap::new();
        let mut digest = Sha256::new();
        digest.update(session.0.to_le_bytes());
        digest.update(session.1.to_le_bytes());
        digest.update(view.revision.to_le_bytes());
        for account in &view.accounts {
            digest.update(account.id.as_bytes());
            digest.update(account.address.as_bytes());
        }
        for grant in &grants {
            digest.update(grant.app_id.as_bytes());
            digest.update(grant.account_id.as_bytes());
            digest.update(grant.expires_at.to_rfc3339());
            digest.update([u8::from(grant.access == Access::Propose)]);
        }
        if err.is_none() && !self.lock_inner().meta.apps_paused {
            for row in apps {
                if row.effective.as_ref().is_some_and(|p| !p.is_paused) {
                    let key = registration(&row.saved);
                    digest.update(key);
                    registrations.insert(row.saved.id, key);
                    agents.push((row.saved.id, row.saved.name));
                }
            }
        }
        if self.shared_session()? != session {
            return Err(STALE.into());
        }
        let revision = u64::from_le_bytes(digest.finalize()[..8].try_into().expect("SHA-256"));
        Ok((
            Snapshot {
                revision,
                accounts: view.accounts,
                connections: view.connections,
                preferred_antseed: view.preferred_antseed,
                activity,
                activity_issues,
                agents,
                registrations,
                grants,
                pending,
            },
            view.revision,
        ))
    }
    pub fn shared_wallet_snapshot(&self) -> Result<Snapshot, String> {
        self.read_wallets().map(|s| s.0)
    }
    pub fn shared_wallet_apply(&self, revision: u64, action: Action) -> Result<Snapshot, String> {
        let session = self.shared_session()?;
        let check = || {
            if self.shared_session()? == session {
                Ok(())
            } else {
                Err(STALE.to_owned())
            }
        };
        let before = self.shared_wallet_snapshot()?;
        if before.revision != revision {
            return Err(STALE.into());
        }
        self.verify_wallet_owner(session.0, &action.reason(&before)?)?;
        let dir = self.data_dir();
        let access = WalletAccess::at(&dir);
        let (after, version) = self.read_wallets()?;
        if after.revision != revision {
            return Err(STALE.into());
        }
        check()?;
        // Boundless uses the same payer for Base and Tempo. An archived payer
        // also disconnects it, even if the subsequent grant cleanup fails.
        let boundless_payer = after
            .connections
            .iter()
            .find(|c| c.app == "tempo")
            .and_then(|c| c.account_id);
        let apply = |op| {
            let changed = match &op {
                Change::Connect("tempo", id) => boundless_payer != Some(*id),
                Change::Disconnect("tempo") => boundless_payer.is_some(),
                Change::Archive(id) => boundless_payer == Some(*id),
                _ => false,
            };
            let connecting = matches!(&op, Change::Connect(..) | Change::ConnectAntseed(..));
            shared_wallet::apply(&dir, version, op, check)?;
            if changed {
                self.revoke_boundless_session("Boundless payer changed");
                self.door_gateway_reload_credentials();
            } else if connecting {
                // The first connection can create the credential store after Door started.
                self.door_gateway_refresh_store();
            }
            Ok::<_, String>(())
        };
        match &action {
            Action::Create {
                label,
                path,
                passphrase,
            } => apply(Change::Create {
                label,
                path,
                passphrase,
            })?,
            Action::Import { label, phrase } => apply(Change::Import { label, phrase })?,
            Action::Restore { path, passphrase } => apply(Change::Restore { path, passphrase })?,
            Action::Backup {
                wallet_id,
                path,
                passphrase,
            } => apply(Change::Backup {
                wallet_id: *wallet_id,
                path,
                passphrase,
            })?,
            Action::NewAddress { wallet_id } => apply(Change::NewAddress(*wallet_id))?,
            Action::Default { account_id } => apply(Change::Default(*account_id))?,
            Action::Archive { account_id } => {
                apply(Change::Archive(*account_id))?;
                access.revoke_account(*account_id)?;
            }
            // The archive generation keeps old grants retired. A stale request
            // must never remove a grant issued after another window unarchived.
            Action::Unarchive { account_id } => apply(Change::Unarchive(*account_id))?,
            Action::Connect { app, account_id } => apply(Change::Connect(app, *account_id))?,
            Action::AntseedPayer {
                app,
                account_id,
                reconnect,
            } => {
                if *reconnect {
                    apply(Change::ConnectAntseed(app, *account_id))?;
                } else {
                    apply(Change::AntseedPayer(app, *account_id))?;
                }
            }
            Action::Disconnect { app } => apply(Change::Disconnect(app))?,
            Action::Grant {
                app_id,
                account_id,
                access: scope,
            } => {
                let _gate = self.dispatch_invalidation_gate.lock().map_err(|_| STALE)?;
                check()?;
                if self.lock_inner().meta.apps_paused
                    || !after.agents.iter().any(|(id, _)| id == app_id)
                {
                    return Err(STALE.into());
                }
                let account = after
                    .accounts
                    .iter()
                    .find(|a| a.id == *account_id && !a.archived)
                    .ok_or(STALE)?;
                access.grant_checked(*app_id, *account_id, &account.address, *scope, |row| {
                    after.registrations.get(app_id) == Some(&registration(row)) && check().is_ok()
                })?;
            }
            Action::Revoke { app_id, account_id } => access.revoke(*app_id, *account_id)?,
            Action::Dismiss { id } => access.dismiss(*id)?,
        }
        {
            let mut g = self.lock_inner();
            g.boundless_verified = None;
            g.pending_presence_nonces.clear();
        }
        check()?;
        self.shared_wallet_snapshot()
    }
}
