//! Expiring, owner-issued access for individual Base accounts and Connected Apps.
//! This ledger has no signing, execution, or key-export operation. Neither a wallet
//! backup nor a Connected Apps registration carries a grant to a new machine.
use crate::app_platform::{DEFAULT_JOURNAL_MAX_BYTES, read_bounded_json};
use crate::state::ConnectedAppRecord;
use crate::storage::{self, SecretStore};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
};
use uuid::Uuid;
use zeroize::Zeroizing;

const AAD: &[u8] = b"cloak-shared-wallet-grants-v1";
const LOCKED: &str =
    "Cannot open wallet permissions. Unlock the device or restore the original data.";
const DENIED: &str = "Open Wallets and grant this connected app access to the selected account.";
const LIMIT: u64 = 4 * 1024 * 1024;
const MAX_GRANTS: usize = 4096;
const MAX_DRAFTS: usize = 512;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Access {
    Receive,
    Propose,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentGrant {
    pub app_id: Uuid,
    pub account_id: Uuid,
    pub address: String,
    pub access: Access,
    pub expires_at: DateTime<Utc>,
}

/// Always Base (8453), native USDC, six decimals. No user-provided calldata,
/// arbitrary token selectors, fee approvals or human-readable transaction labels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaymentDraft {
    pub id: Uuid,
    pub app_id: Uuid,
    pub account_id: Uuid,
    pub address: String,
    pub recipient: String,
    pub amount_micro_usdc: u64,
    pub created_at: DateTime<Utc>,
}

#[derive(Serialize, Deserialize)]
struct Registration {
    account_generation: u64,
    key_hash: String,
    added_at: DateTime<Utc>,
    grant: AgentGrant,
}

#[derive(Serialize, Deserialize)]
struct Request {
    request_id: Uuid,
    draft: PaymentDraft,
    dismissed: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    entries: Vec<Registration>,
    requests: Vec<Request>,
}

impl Ledger {
    fn remove(&mut self, app_id: Option<Uuid>, account_id: Uuid) {
        let keep = |app, account| account != account_id || app_id.is_some_and(|a| a != app);
        self.entries
            .retain(|row| keep(row.grant.app_id, row.grant.account_id));
        self.requests
            .retain(|req| keep(req.draft.app_id, req.draft.account_id));
    }

    fn expire(&mut self, now: DateTime<Utc>) {
        self.entries.retain(|row| row.grant.expires_at > now);
        let allowed: HashSet<_> = self
            .entries
            .iter()
            .filter(|row| row.grant.access == Access::Propose)
            .map(|row| (row.grant.app_id, row.grant.account_id))
            .collect();
        self.requests.retain(|req| {
            req.draft.created_at + Duration::hours(24) > now
                && allowed.contains(&(req.draft.app_id, req.draft.account_id))
        });
    }
}

pub struct ProposalReceipt {
    pub id: Uuid,
    pub created: bool,
}

type Accounts = HashMap<Uuid, (String, u64)>;

fn active_accounts(dir: &Path) -> Result<Accounts, String> {
    let (accounts, generations) = crate::shared_wallet::accounts_with_generations(dir)?;
    let mut active = Accounts::new();
    for a in accounts.into_iter().filter(|a| !a.archived) {
        let generation = generations.get(&a.id).copied().unwrap_or_default();
        if active.insert(a.id, (a.address, generation)).is_some() {
            return Err(DENIED.into());
        }
    }
    Ok(active)
}

impl Registration {
    fn matches(&self, app: &ConnectedAppRecord) -> bool {
        self.grant.app_id == app.id
            && self.key_hash == app.key_sha256_hex
            && self.added_at == app.added_at
    }

    fn current_account(&self, accounts: &Accounts) -> bool {
        accounts
            .get(&self.grant.account_id)
            .is_some_and(|(address, generation)| {
                *generation == self.account_generation
                    && address.eq_ignore_ascii_case(&self.grant.address)
            })
    }
}

pub struct WalletAccess {
    dir: PathBuf,
    path: PathBuf,
    store: SecretStore,
}

fn app_records(dir: &Path) -> Result<Vec<ConnectedAppRecord>, String> {
    read_bounded_json::<Vec<ConnectedAppRecord>>(
        &dir.join("connected-apps.json"),
        DEFAULT_JOURNAL_MAX_BYTES,
    )
    .map_err(|_| DENIED)?
    .ok_or_else(|| DENIED.to_owned())
}

fn registration(dir: &Path, app_id: Uuid) -> Result<ConnectedAppRecord, String> {
    let apps = app_records(dir)?;
    let app = apps.iter().find(|app| app.id == app_id).ok_or(DENIED)?;
    if app.id.is_nil()
        || app.policy.is_paused
        || app.key_sha256_hex.len() != 64
        || !app.key_sha256_hex.bytes().all(|b| b.is_ascii_hexdigit())
        || apps
            .iter()
            .filter(|a| {
                a.id == app_id || a.key_sha256_hex.eq_ignore_ascii_case(&app.key_sha256_hex)
            })
            .count()
            != 1
    {
        return Err(DENIED.into());
    }
    Ok(app.clone())
}

fn address(value: &str) -> Result<String, String> {
    let err = "Use a nonzero 0x address and check its capitalization.";
    if !crate::vault::is_valid_evm_address(value) {
        return Err(err.into());
    }
    let hex = &value[2..];
    let bytes = hex::decode(hex).map_err(|_| err)?;
    let normalized = crate::credentials::to_eip55_checksum(&bytes);
    if bytes.iter().all(|&b| b == 0)
        || (hex.bytes().any(|b| b.is_ascii_uppercase())
            && hex.bytes().any(|b| b.is_ascii_lowercase())
            && value != normalized)
    {
        return Err(err.into());
    }
    Ok(normalized)
}

impl WalletAccess {
    pub fn at(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            path: dir.join("wallet").join("agent-access.seal"),
            store: SecretStore::new(dir),
        }
    }

    pub(crate) fn check_saved_access(&self) -> Result<(), String> {
        self.load().map(|_| ())
    }

    fn load(&self) -> Result<Ledger, String> {
        storage::reject_symlink_path(&self.path).map_err(|_| LOCKED)?;
        let Some(raw) =
            storage::read_bounded_regular_file_if_present(&self.path, LIMIT, "Wallet permissions")
                .map_err(|_| LOCKED)?
        else {
            return Ok(Ledger::default());
        };
        let plain = Zeroizing::new(self.store.unprotect(&raw, AAD).map_err(|_| LOCKED)?);
        let mut ledger: Ledger = serde_json::from_slice(&plain).map_err(|_| LOCKED)?;
        ledger.expire(Utc::now());
        Ok(ledger)
    }

    // Keep revalidation, request deduplication, revocation and commit under
    // the same process/file lock. Never repair unreadable state by replacing it.
    fn locked<T>(&self, op: impl FnOnce(Ledger) -> Result<T, String>) -> Result<T, String> {
        storage::reject_symlink_path(&self.path).map_err(|_| LOCKED)?;
        storage::with_file_lock(&self.path, || -> io::Result<_> {
            Ok(self.load().and_then(op))
        })
        .map_err(|_| LOCKED)?
    }

    fn save(&self, ledger: &Ledger, approved: impl FnOnce() -> bool) -> Result<(), String> {
        if ledger.entries.is_empty() && !self.path.try_exists().map_err(|_| LOCKED)? {
            return Ok(());
        }
        let plain = Zeroizing::new(serde_json::to_vec(ledger).map_err(|_| LOCKED)?);
        let sealed = crate::shared_wallet::protect(&self.dir, &plain, AAD)?;
        if sealed.len() as u64 > LIMIT {
            return Err("Wallet permissions storage is full.".into());
        }
        // The system keyring can block or prompt. Check again just before replacing the file.
        if !approved() {
            return Err(DENIED.into());
        }
        storage::write_owner_only_atomically(&self.path, &sealed).map_err(|_| LOCKED.to_owned())
    }

    fn update(&self, change: impl FnOnce(&mut Ledger) -> Result<(), String>) -> Result<(), String> {
        self.locked(|mut ledger| {
            change(&mut ledger)?;
            self.save(&ledger, || true)
        })
    }

    /// Called by the owner service after approval of this precise app and account.
    pub fn grant_checked(
        &self,
        app_id: Uuid,
        account_id: Uuid,
        public_address: &str,
        access: Access,
        approved: impl Fn(&ConnectedAppRecord) -> bool,
    ) -> Result<(), String> {
        let address = address(public_address)?;
        self.locked(|mut ledger| {
            let (_, account_generation) = active_accounts(&self.dir)?
                .remove(&account_id)
                .filter(|(source, _)| source.eq_ignore_ascii_case(&address))
                .ok_or("The account has changed. Reopen Wallets.")?;
            let app = registration(&self.dir, app_id)?;
            if !approved(&app) {
                return Err(DENIED.into());
            }
            let grant = AgentGrant {
                app_id,
                account_id,
                address,
                access,
                expires_at: Utc::now() + Duration::hours(24),
            };
            // An explicit downgrade, rotation or account replacement also cancels drafts.
            if ledger.entries.iter().any(|row| {
                row.grant.app_id == app_id
                    && row.grant.account_id == account_id
                    && (row.account_generation != account_generation
                        || row.key_hash != app.key_sha256_hex
                        || row.added_at != app.added_at
                        || row.grant.address != grant.address
                        || access == Access::Receive)
            }) {
                ledger.remove(Some(app_id), account_id);
            }
            ledger
                .entries
                .retain(|row| row.grant.app_id != app_id || row.grant.account_id != account_id);
            if ledger.entries.len() >= MAX_GRANTS {
                return Err("Revoke an unused wallet connection first.".into());
            }
            ledger.entries.push(Registration {
                account_generation,
                key_hash: app.key_sha256_hex.clone(),
                added_at: app.added_at,
                grant,
            });
            self.save(&ledger, || {
                registration(&self.dir, app_id).is_ok_and(|now| {
                    now.key_sha256_hex == app.key_sha256_hex
                        && now.added_at == app.added_at
                        && approved(&now)
                })
            })
        })
    }

    pub fn revoke(&self, app_id: Uuid, account_id: Uuid) -> Result<(), String> {
        self.update(|ledger| {
            ledger.remove(Some(app_id), account_id);
            Ok(())
        })
    }

    pub fn revoke_account(&self, account_id: Uuid) -> Result<(), String> {
        self.update(|ledger| {
            ledger.remove(None, account_id);
            Ok(())
        })
    }

    /// Only the owner UI sees the inventory and drafts. A restored account never
    /// revives a grant, even if archiving was interrupted before ledger cleanup.
    pub fn owner_snapshot(&self) -> Result<(Vec<AgentGrant>, Vec<PaymentDraft>), String> {
        let mut ledger = self.load()?;
        if !ledger.entries.is_empty() {
            let accounts = active_accounts(&self.dir)?;
            // Paused and disconnected permissions stay revocable. Never attribute an
            // old permission or draft to a replacement registration with the same UUID.
            let apps: HashMap<_, _> = app_records(&self.dir)
                .unwrap_or_default()
                .into_iter()
                .map(|app| (app.id, app))
                .collect();
            ledger.entries.retain(|row| {
                row.current_account(&accounts)
                    && apps
                        .get(&row.grant.app_id)
                        .is_none_or(|app| row.matches(app))
            });
            ledger.expire(Utc::now());
        }
        let grants = ledger.entries.into_iter().map(|row| row.grant).collect();
        let pending = ledger
            .requests
            .into_iter()
            .filter(|r| !r.dismissed)
            .map(|r| r.draft)
            .collect();
        Ok((grants, pending))
    }

    pub fn dismiss(&self, id: Uuid) -> Result<(), String> {
        self.update(|ledger| {
            let row = ledger
                .requests
                .iter_mut()
                .find(|r| r.draft.id == id)
                .ok_or("This proposal has expired or was revoked.")?;
            // Keep a tombstone until expiration. A retry must not re-open the proposal.
            row.dismissed = true;
            Ok(())
        })
    }

    fn live_grants(&self, ledger: &Ledger, app_id: Uuid) -> Result<Vec<AgentGrant>, String> {
        let app = registration(&self.dir, app_id)?;
        let rows: Vec<_> = ledger
            .entries
            .iter()
            .filter(|row| row.matches(&app))
            .collect();
        if rows.is_empty() {
            return Err(DENIED.into());
        }
        // The host may open sealed account metadata; no key, label, other account
        // or provider association ever appears in a response to a Connected App.
        let accounts = active_accounts(&self.dir).map_err(|_| DENIED)?;
        let now = Utc::now();
        let grants: Vec<_> = rows
            .into_iter()
            .filter(|row| row.grant.expires_at > now && row.current_account(&accounts))
            .map(|row| row.grant.clone())
            .collect();
        if grants.is_empty() {
            return Err(DENIED.into());
        }
        Ok(grants)
    }

    pub fn authorized(&self, app_id: Uuid) -> Result<Vec<AgentGrant>, String> {
        self.locked(|ledger| self.live_grants(&ledger, app_id))
    }

    pub fn propose(
        &self,
        app_id: Uuid,
        account_id: Uuid,
        recipient: &str,
        amount_micro_usdc: u64,
        request_id: Uuid,
        still_active: impl Fn() -> bool,
    ) -> Result<ProposalReceipt, String> {
        let recipient = address(recipient)?;
        if amount_micro_usdc == 0 || request_id.is_nil() {
            return Err("Enter a positive USDC amount and a unique request ID.".into());
        }
        self.locked(|mut ledger| {
            let grant = self
                .live_grants(&ledger, app_id)?
                .into_iter()
                .find(|g| g.account_id == account_id && g.access == Access::Propose)
                .ok_or(DENIED)?;
            if grant.address == recipient || !still_active() {
                return Err(DENIED.into());
            }
            let mut count = 0;
            for row in ledger.requests.iter().filter(|r| r.draft.app_id == app_id) {
                count += 1;
                if row.request_id == request_id {
                    return if row.draft.account_id == account_id
                        && row.draft.address == grant.address
                        && row.draft.amount_micro_usdc == amount_micro_usdc
                        && row.draft.recipient == recipient
                        && !row.dismissed
                    {
                        Ok(ProposalReceipt {
                            id: row.draft.id,
                            created: false,
                        })
                    } else {
                        Err("This request ID was already used or dismissed.".into())
                    };
                }
            }
            if count >= 16 || ledger.requests.len() >= MAX_DRAFTS {
                return Err("Wallet draft limit reached. Wait for older drafts to expire.".into());
            }
            let draft = PaymentDraft {
                id: Uuid::new_v4(),
                app_id,
                account_id,
                address: grant.address,
                recipient,
                amount_micro_usdc,
                created_at: Utc::now(),
            };
            let id = draft.id;
            ledger.requests.push(Request {
                draft,
                request_id,
                dismissed: false,
            });
            self.save(&ledger, || grant.expires_at > Utc::now() && still_active())?;
            Ok(ProposalReceipt { id, created: true })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credentials::EncryptedCredentialStore;
    use crate::shared_wallet::{self, Change};
    use crate::vault::WalletKind;

    const RECIPIENT: &str = "0x1111111111111111111111111111111111111111";

    struct Fixture {
        _temp: tempfile::TempDir,
        access: WalletAccess,
        app: ConnectedAppRecord,
        account: Uuid,
        address: String,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path();
            let mut store = EncryptedCredentialStore::open(
                dir.join("credentials.enc"),
                SecretStore::with_local_key_file(dir),
            )
            .unwrap();
            let account = store
                .create_wallet(WalletKind::Venice, "owner only")
                .unwrap();
            let app = ConnectedAppRecord::new("test agent", "test-registration");
            let access = WalletAccess::at(dir);
            let f = Self {
                _temp: temp,
                access,
                app,
                account: account.id,
                address: account.address,
            };
            f.write_apps(&[&f.app]);
            f
        }
        fn write_apps(&self, apps: &[&ConnectedAppRecord]) {
            std::fs::write(
                self.access.dir.join("connected-apps.json"),
                serde_json::to_vec(apps).unwrap(),
            )
            .unwrap();
        }
        fn grant(&self, access: Access) -> Result<(), String> {
            self.access
                .grant_checked(self.app.id, self.account, &self.address, access, |a| {
                    a.key_sha256_hex == self.app.key_sha256_hex
                })
        }
        fn propose(&self, id: Uuid, amount: u64) -> Result<Uuid, String> {
            self.access
                .propose(self.app.id, self.account, RECIPIENT, amount, id, || true)
                .map(|receipt| receipt.id)
        }
    }

    #[test]
    fn grants_require_live_registration_account_address_and_owner() {
        let f = Fixture::new();
        let access = &f.access;
        assert!(access.authorized(f.app.id).is_err());
        assert!(
            access
                .grant_checked(f.app.id, f.account, RECIPIENT, Access::Propose, |_| true)
                .is_err()
        );
        assert!(
            access
                .grant_checked(f.app.id, f.account, &f.address, Access::Propose, |_| false)
                .is_err()
        );
        assert!(access.owner_snapshot().unwrap().0.is_empty());
        let other = ConnectedAppRecord::new(&f.app.name, "different-key");
        f.write_apps(&[&f.app, &other]);
        f.grant(Access::Receive).unwrap();
        let view = access.authorized(f.app.id).unwrap();
        assert_eq!(view.len(), 1);
        assert_eq!(view[0].address, f.address);
        assert_eq!(view[0].access, Access::Receive);
        assert!(access.authorized(other.id).is_err());
        assert!(f.propose(Uuid::new_v4(), 1).is_err());
        f.grant(Access::Propose).unwrap();
        f.propose(Uuid::new_v4(), 1).unwrap();
        let mut replacement = f.app.clone();
        replacement.key_sha256_hex = other.key_sha256_hex.clone();
        f.write_apps(&[&replacement]);
        assert!(f.grant(Access::Propose).is_err());
        assert!(access.authorized(f.app.id).is_err());
        assert_eq!(access.owner_snapshot().unwrap(), (vec![], vec![]));
        let mut paused = f.app.clone();
        paused.policy.is_paused = true;
        f.write_apps(&[&paused]);
        assert_eq!(access.owner_snapshot().unwrap().0.len(), 1);
        assert!(access.authorized(f.app.id).is_err());
        assert!(f.grant(Access::Propose).is_err());
        f.write_apps(&[&f.app, &f.app]);
        assert!(access.authorized(f.app.id).is_err());
        f.write_apps(&[]);
        assert!(access.authorized(f.app.id).is_err());
        access.revoke(f.app.id, f.account).unwrap();
        f.write_apps(&[&f.app]);
        assert!(access.authorized(f.app.id).is_err());
    }

    #[test]
    fn payment_drafts_are_opaque_durable_and_idempotent() {
        let f = Fixture::new();
        f.grant(Access::Propose).unwrap();
        let id = Uuid::new_v4();
        let draft = f.propose(id, 1_500_000).unwrap();
        let reopened = WalletAccess::at(&f.access.dir);
        assert_eq!(draft, f.propose(id, 1_500_000).unwrap());
        assert!(f.propose(id, 2_000_000).is_err());
        let pending = reopened.owner_snapshot().unwrap().1;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].amount_micro_usdc, 1_500_000);
        let raw = std::fs::read(&reopened.path).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains(RECIPIENT));
        reopened.dismiss(draft).unwrap();
        assert!(f.propose(id, 1_500_000).is_err());
        assert!(f.access.owner_snapshot().unwrap().1.is_empty());
        f.propose(Uuid::new_v4(), 1).unwrap();
        f.grant(Access::Receive).unwrap();
        assert!(reopened.owner_snapshot().unwrap().1.is_empty());
        assert!(f.propose(Uuid::new_v4(), 1).is_err());
    }

    #[test]
    fn drafts_reject_invalid_payments_and_an_expired_session() {
        let f = Fixture::new();
        f.grant(Access::Propose).unwrap();
        for bad in [
            &f.address,
            "0x0000000000000000000000000000000000000000",
            "0x00",
            "0x52908400098527886E0F7030069857D2E4169Ee7",
        ] {
            assert!(
                f.access
                    .propose(f.app.id, f.account, bad, 1, Uuid::new_v4(), || true)
                    .is_err()
            );
        }
        assert!(f.propose(Uuid::new_v4(), 0).is_err());
        assert!(f.propose(Uuid::nil(), 1).is_err());
        assert!(
            f.access
                .propose(f.app.id, f.account, RECIPIENT, 1, Uuid::new_v4(), || false)
                .is_err()
        );
        assert!(
            f.access
                .propose(
                    f.app.id,
                    Uuid::new_v4(),
                    RECIPIENT,
                    1,
                    Uuid::new_v4(),
                    || true
                )
                .is_err()
        );
        assert!(f.access.owner_snapshot().unwrap().1.is_empty());
    }

    #[test]
    fn expiry_and_archival_invalidate_account_access() {
        let f = Fixture::new();
        f.grant(Access::Propose).unwrap();
        f.propose(Uuid::new_v4(), 1).unwrap();
        f.access
            .update(|ledger| {
                ledger.entries[0].grant.expires_at = Utc::now();
                Ok(())
            })
            .unwrap();
        assert!(f.access.authorized(f.app.id).is_err());
        assert!(f.access.owner_snapshot().unwrap().1.is_empty());
        f.grant(Access::Propose).unwrap();
        f.propose(Uuid::new_v4(), 1).unwrap();
        shared_wallet::apply(&f.access.dir, 0, Change::Archive(f.account), || Ok(())).unwrap();
        assert!(f.access.authorized(f.app.id).is_err());
        assert!(f.propose(Uuid::new_v4(), 1).is_err());
        assert!(f.grant(Access::Receive).is_err());
        shared_wallet::apply(&f.access.dir, 1, Change::Unarchive(f.account), || Ok(())).unwrap();
        assert!(f.access.authorized(f.app.id).is_err());
        assert_eq!(f.access.owner_snapshot().unwrap(), (vec![], vec![]));
        f.grant(Access::Propose).unwrap();
        assert!(f.access.owner_snapshot().unwrap().1.is_empty());
        f.access.revoke_account(f.account).unwrap();
        assert!(f.access.owner_snapshot().unwrap().0.is_empty());
    }

    #[test]
    fn concurrent_retries_create_one_draft_and_session_changes_abort_commits() {
        let f = Fixture::new();
        f.grant(Access::Propose).unwrap();
        let calls = std::cell::Cell::new(0);
        let id = Uuid::new_v4();
        assert!(
            f.access
                .propose(f.app.id, f.account, RECIPIENT, 1, id, || {
                    calls.set(calls.get() + 1);
                    calls.get() == 1
                })
                .is_err()
        );
        assert!(f.access.owner_snapshot().unwrap().1.is_empty());
        let propose = || {
            f.access
                .propose(f.app.id, f.account, RECIPIENT, 1, id, || true)
                .unwrap()
        };
        let (a, b) = std::thread::scope(|scope| {
            let other = scope.spawn(propose);
            (propose(), other.join().unwrap())
        });
        assert_eq!(a.id, b.id);
        assert_ne!(a.created, b.created);
        assert_eq!(f.access.owner_snapshot().unwrap().1.len(), 1);
    }

    #[test]
    fn unreadable_grants_are_denied_without_overwriting_corruption() {
        let f = Fixture::new();
        f.grant(Access::Receive).unwrap();
        std::fs::write(&f.access.path, b"damaged").unwrap();
        assert!(f.access.authorized(f.app.id).is_err());
        assert!(f.grant(Access::Propose).is_err());
        assert_eq!(std::fs::read(&f.access.path).unwrap(), b"damaged");
    }
}
