//! Account routing for local EVM signers. No app label doubles as a private key.
//! Old provider keys stay in credentials.enc. Their original ordering and backup
//! format never change. A connection stores an ID plus the exact reviewed address.
mod backup;
#[cfg(test)]
mod tests;

use crate::credentials::{
    EncryptedCredentialStore, VaultWalletSummary, WalletSigningKey, derive_eip55_address,
};
use crate::storage::{self, SecretStore};
use crate::vault::WalletKind;
use bip32::{DerivationPath, XPrv};
use bip39::Mnemonic;
use k256::ecdsa::SigningKey;
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use uuid::Uuid;
use zeroize::Zeroizing;

const FILE: &str = "wallet/accounts.seal";
// A missing registry must not quietly turn a disconnect back into a legacy payer.
const MARKER: &str = "wallet/accounts.initialized";

pub fn has_routing_state(dir: &Path) -> bool {
    [FILE, MARKER]
        .iter()
        .any(|file| !matches!(dir.join(file).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound))
}
const AAD: &[u8] = b"cloak-shared-accounts-v1";
// A previous writer must refuse the envelope instead of dropping the new fields.
const V2: &[u8] = b"cloak-shared-accounts-v2\0";
const LIMIT: u64 = 4 * 1024 * 1024;
const MAX_ADDRESSES: u32 = 4096;
const LOCKED: &str = "Could not unlock shared wallets. Existing wallets have been kept.";
const STALE: &str = "Wallet selection changed. Refresh and review it again.";
const RNG: &str = "Secure randomness unavailable.";
const BAD: &str = "Could not verify the selected account.";
const ARCHIVED: &str = "This account is archived. Restore it before using it.";
const DUPLICATE: &str =
    "This wallet is already in this profile. Your existing accounts are unchanged.";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Account {
    pub id: Uuid,
    pub wallet_id: Option<Uuid>,
    pub index: u32,
    pub label: String,
    pub address: String,
    pub archived: bool,
    pub default: bool,
    /// Number of children covered by the last verified recovery file, when known.
    #[serde(default)]
    pub backed_up_count: Option<u32>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Inherited,
    Chosen,
    Disconnected,
    Unconfigured,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub app: String,
    pub label: String,
    pub account_id: Option<Uuid>,
    pub asset_network: &'static str,
    pub state: ConnectionState,
}
#[derive(Clone, Debug)]
pub struct View {
    pub revision: u64,
    pub accounts: Vec<Account>,
    pub connections: Vec<Connection>,
    pub preferred_antseed: Option<String>,
}

// Shipped provider adapters only. Additional packs can declare independent slots.
pub const PROVIDERS: &[(&str, WalletKind, &str)] = &[
    ("venice", WalletKind::Venice, "Venice"),
    ("tempo", WalletKind::Tempo, "Boundless · Base and Tempo"),
    ("arc", WalletKind::Arc, "Arc · bridge quotes"),
    ("surplus", WalletKind::Surplus, "Surplus"),
    ("opengradient", WalletKind::OpenGradient, "OpenGradient"),
    ("arkhai", WalletKind::Arkhai, "Arkhai"),
];

/// An integration declares a payment role, not another custody format. New roles
/// start disconnected. Only an established adapter may specify a legacy payer.
#[derive(Clone, Copy)]
struct Role<'a> {
    app: &'a str,
    label: &'a str,
    legacy: Option<WalletKind>,
}

fn roles() -> impl Iterator<Item = Role<'static>> {
    PROVIDERS
        .iter()
        .chain(PAYMENT_SLOTS)
        .map(|&(app, kind, label)| Role {
            app,
            label,
            legacy: Some(kind),
        })
        .chain(NEW_ROLES.iter().copied())
}

const NEW_ROLES: &[Role<'static>] = &[];

// Each secondary consumer has its own connection. Its compatibility payer is
// the original account, never the currently routed payer of a different app.
pub const PAYMENT_SLOTS: &[(&str, WalletKind, &str)] = &[
    (
        "openrouter.credits",
        WalletKind::Tempo,
        "OpenRouter · Tempo credits",
    ),
    ("antseed.tempo", WalletKind::Tempo, "Antseed · top up 1"),
    ("antseed.surplus", WalletKind::Surplus, "Antseed · top up 2"),
    ("antseed.venice", WalletKind::Venice, "Antseed · top up 3"),
];

#[derive(Serialize, Deserialize)]
struct Root {
    id: Uuid,
    label: String,
    sealed: Vec<u8>,
    addresses: Vec<Address>,
    #[serde(default)]
    backed_up_count: Option<u32>,
}
#[derive(Serialize, Deserialize)]
struct Address {
    id: Uuid,
    value: String,
}
#[derive(Serialize, Deserialize)]
struct Binding {
    id: Uuid,
    address: String,
}
#[derive(Serialize, Deserialize, Default)]
struct Registry {
    revision: u64,
    roots: Vec<Root>,
    default: Option<Uuid>,
    archived: BTreeSet<Uuid>,
    #[serde(default)]
    archived_generation: BTreeMap<Uuid, u64>,
    // In v1 only, absence meant "use the first legacy wallet of that kind".
    // A v2 profile always has a public list, even when there are no legacy keys.
    #[serde(default)]
    legacy: Option<Vec<VaultWalletSummary>>,
    #[serde(default)]
    inherited: BTreeSet<String>,
    #[serde(default)]
    preferred_antseed: Option<String>,
    apps: BTreeMap<String, Option<Binding>>,
}

fn checked_name(s: &str) -> Result<String, String> {
    let s = s.trim();
    if s.is_empty()
        || s.len() > 96
        || s.chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return Err("Use a short, single-line wallet name.".into());
    }
    Ok(s.to_owned())
}

fn branch(entropy: &[u8]) -> Result<XPrv, String> {
    let mnemonic = Mnemonic::from_entropy(entropy).map_err(|_| BAD)?;
    let seed = Zeroizing::new(mnemonic.to_seed_normalized(""));
    let path: DerivationPath = "m/44'/60'/0'/0".parse().map_err(|_| BAD)?;
    XPrv::derive_from_path(&seed[..], &path).map_err(|_| BAD.into())
}
fn child(parent: &XPrv, index: u32) -> Result<SigningKey, String> {
    let child = parent
        .derive_child(bip32::ChildNumber::new(index, false).map_err(|_| BAD)?)
        .map_err(|_| BAD)?;
    Ok(child.private_key().clone())
}

impl Root {
    fn entropy(&self, dir: &Path) -> Result<Zeroizing<Vec<u8>>, String> {
        SecretStore::new(dir)
            .unprotect(&self.sealed, self.id.as_bytes())
            .map(Zeroizing::new)
            .map_err(|_| LOCKED.into())
    }
    fn add(&mut self, branch: &XPrv) -> Result<(), String> {
        let index = self.addresses.len() as u32;
        if index >= MAX_ADDRESSES {
            return Err("This wallet has reached its address limit.".into());
        }
        let value = derive_eip55_address(&child(branch, index)?);
        self.addresses.push(Address {
            id: Uuid::new_v4(),
            value,
        });
        Ok(())
    }
}
fn load(dir: &Path) -> Result<Registry, String> {
    storage::reject_symlink_path(&dir.join("wallet")).map_err(|_| LOCKED)?;
    let Some(bytes) =
        storage::read_bounded_regular_file_if_present(&dir.join(FILE), LIMIT, "shared wallets")
            .map_err(|_| LOCKED)?
    else {
        if has_routing_state(dir) {
            return Err(LOCKED.into());
        }
        return Ok(Registry::default());
    };
    decode(dir, &bytes)
}

fn decode(dir: &Path, bytes: &[u8]) -> Result<Registry, String> {
    let v2 = bytes.strip_prefix(V2);
    let raw = Zeroizing::new(
        SecretStore::new(dir)
            .unprotect(v2.unwrap_or(bytes), if v2.is_some() { V2 } else { AAD })
            .map_err(|_| LOCKED)?,
    );
    let reg: Registry = serde_json::from_slice(&raw).map_err(|_| LOCKED)?;
    if v2.is_some() != reg.legacy.is_some() {
        return Err(LOCKED.into());
    }
    Ok(reg)
}
fn credentials(dir: &Path) -> Result<EncryptedCredentialStore, String> {
    EncryptedCredentialStore::open(dir.join("credentials.enc"), SecretStore::new(dir))
        .map_err(|_| LOCKED.into())
}
pub(crate) fn eligible(kind: WalletKind) -> bool {
    PROVIDERS.iter().any(|(_, k, _)| *k == kind)
}
impl Registry {
    fn view(&self, store: &EncryptedCredentialStore) -> View {
        self.project(store, roles())
    }

    fn project<'a>(
        &self,
        store: &EncryptedCredentialStore,
        slots: impl Iterator<Item = Role<'a>>,
    ) -> View {
        self.project_rows(&store.list_wallets(), slots)
    }

    fn project_rows<'a>(
        &self,
        legacy: &[VaultWalletSummary],
        slots: impl Iterator<Item = Role<'a>>,
    ) -> View {
        let mut accounts: Vec<_> = legacy
            .iter()
            .filter(|w| eligible(w.kind))
            .map(|w| Account {
                id: w.id,
                label: w.label.clone(),
                address: w.address.clone(),
                wallet_id: None,
                backed_up_count: None,
                index: 0,
                archived: self.archived.contains(&w.id),
                default: self.default == Some(w.id),
            })
            .collect();
        for root in &self.roots {
            for (i, a) in root.addresses.iter().enumerate() {
                let label = if i == 0 {
                    root.label.clone()
                } else {
                    format!("{} · {}", root.label, i + 1)
                };
                accounts.push(Account {
                    id: a.id,
                    address: a.value.clone(),
                    label,
                    index: i as u32,
                    wallet_id: Some(root.id),
                    backed_up_count: root.backed_up_count,
                    archived: self.archived.contains(&a.id),
                    default: self.default == Some(a.id),
                });
            }
        }
        let by_id: BTreeMap<_, _> = accounts.iter().map(|a| (a.id, a)).collect();
        let connections: Vec<_> = slots
            .map(
                |Role {
                     app,
                     label,
                     legacy: kind,
                 }| {
                    use ConnectionState::*;
                    let (account_id, state) = match self.apps.get(app) {
                        Some(Some(b)) => match by_id.get(&b.id) {
                            Some(a) if !a.archived && a.address == b.address => (
                                Some(b.id),
                                if self.inherited.contains(app) {
                                    Inherited
                                } else {
                                    Chosen
                                },
                            ),
                            _ => (None, Unavailable),
                        },
                        Some(None) => (None, Disconnected),
                        None if self.legacy.is_none() => {
                            match kind.and_then(|k| legacy.iter().find(|w| w.kind == k)) {
                                Some(w) if !self.archived.contains(&w.id) => {
                                    (Some(w.id), Inherited)
                                }
                                _ => (None, Unconfigured),
                            }
                        }
                        None => (None, Unconfigured),
                    };
                    let asset_network = match app {
                        "openrouter.credits" => "OUSD or USDC.e · Tempo",
                        "tempo" => "USDC.e · Tempo",
                        "opengradient" => "OPG · Base",
                        "arc" => "Quote address only",
                        "arkhai" => "Escrow · network in review",
                        "venice" | "surplus" | "antseed.tempo" | "antseed.surplus"
                        | "antseed.venice" => "USDC · Base",
                        _ => "No payment role",
                    };
                    Connection {
                        app: app.to_owned(),
                        label: label.to_owned(),
                        account_id,
                        state,
                        asset_network,
                    }
                },
            )
            .collect();
        let preferred_antseed = self
            .preferred_antseed
            .as_ref()
            .filter(|app| {
                connections
                    .iter()
                    .any(|c| &c.app == *app && c.account_id.is_some() && is_antseed(app))
            })
            .cloned();
        View {
            accounts,
            connections,
            preferred_antseed,
            revision: self.revision,
        }
    }

    fn bind(&mut self, app: String, binding: Option<Binding>) {
        self.inherited.remove(&app);
        if self.preferred_antseed.as_ref() == Some(&app) {
            self.preferred_antseed = None;
        }
        self.apps.insert(app, binding);
    }

    fn key(
        &self,
        dir: &Path,
        store: &EncryptedCredentialStore,
        a: &Account,
    ) -> Result<SigningKey, String> {
        if self.archived.contains(&a.id) {
            return Err(ARCHIVED.into());
        }
        let key = if let Some(w) = a.wallet_id {
            let root = self.roots.iter().find(|r| r.id == w).ok_or(BAD)?;
            child(&branch(&root.entropy(dir)?)?, a.index)?
        } else {
            let (addr, hex) = store.wallet_private_key_by_id(a.id).ok_or(BAD)?;
            if addr != a.address {
                return Err(STALE.into());
            }
            let mut bytes = Zeroizing::new([0; 32]);
            hex::decode_to_slice(hex.trim_start_matches("0x"), &mut *bytes).map_err(|_| BAD)?;
            SigningKey::from_slice(&*bytes).map_err(|_| BAD)?
        };
        if !derive_eip55_address(&key).eq_ignore_ascii_case(&a.address) {
            return Err(BAD.into());
        }
        Ok(key)
    }
}

pub fn is_antseed(app: &str) -> bool {
    PAYMENT_SLOTS
        .iter()
        .any(|(slot, _, _)| slot.starts_with("antseed.") && *slot == app)
}

impl View {
    pub fn active_account(&self, app: &str) -> Option<&Account> {
        let id = self
            .connections
            .iter()
            .find(|c| {
                c.app == app
                    && matches!(
                        c.state,
                        ConnectionState::Chosen | ConnectionState::Inherited
                    )
            })?
            .account_id?;
        self.accounts.iter().find(|a| !a.archived && a.id == id)
    }
}

pub fn snapshot(dir: &Path) -> Result<View, String> {
    let reg = load(dir)?;
    match &reg.legacy {
        Some(rows) => Ok(reg.project_rows(rows, roles())),
        None => Ok(reg.view(&credentials(dir)?)),
    }
}

/// Listing must never open credentials or resolve a signing key.
pub fn public_snapshot(dir: &Path) -> Result<View, String> {
    let reg = load(dir)?;
    match reg.legacy.as_deref() {
        Some(rows) => Ok(reg.project_rows(rows, roles())),
        None if !has_routing_state(dir)
            && !dir
                .join("credentials.enc")
                .try_exists()
                .map_err(|_| LOCKED)? =>
        {
            Ok(reg.project_rows(&[], roles()))
        }
        None => Err("Unlock your profile to load wallet accounts.".into()),
    }
}

pub fn accounts(dir: &Path) -> Result<Vec<Account>, String> {
    Ok(snapshot(dir)?.accounts)
}

pub fn accounts_with_generations(
    dir: &Path,
) -> Result<(Vec<Account>, BTreeMap<Uuid, u64>), String> {
    let reg = load(dir)?;
    let view = match &reg.legacy {
        Some(rows) => reg.project_rows(rows, roles()),
        None => reg.view(&credentials(dir)?),
    };
    Ok((view.accounts, reg.archived_generation))
}

/// Borrow secrets from the owner prompt. No action can be serialized or logged.
pub enum Change<'a> {
    Create {
        label: &'a str,
        path: &'a Path,
        passphrase: &'a str,
    },
    Import {
        label: &'a str,
        phrase: &'a str,
    },
    Restore {
        path: &'a Path,
        passphrase: &'a str,
    },
    Backup {
        wallet_id: Uuid,
        path: &'a Path,
        passphrase: &'a str,
    },
    NewAddress(Uuid),
    Default(Uuid),
    Archive(Uuid),
    Unarchive(Uuid),
    Connect(&'a str, Uuid),
    Disconnect(&'a str),
    AntseedPayer(&'a str, Uuid),
    ConnectAntseed(&'a str, Uuid),
}

pub(crate) fn protect(dir: &Path, raw: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
    let sealed = SecretStore::new(dir)
        .protect(raw, aad)
        .map_err(|_| LOCKED)?;
    if !cfg!(test)
        && SecretStore::envelope_backing(&sealed) == Some(storage::SecretBacking::LocalKeyFile)
    {
        return Err("Enable the system keyring to store shared wallets.".into());
    }
    Ok(sealed)
}

impl Registry {
    fn add_root(
        &mut self,
        dir: &Path,
        view: &View,
        name: &str,
        entropy: &[u8],
        count: u32,
    ) -> Result<(), String> {
        let name = checked_name(name)?;
        let branch = branch(entropy)?;
        let id = Uuid::new_v4();
        let mut root = Root {
            id,
            label: name,
            sealed: protect(dir, entropy, id.as_bytes())?,
            addresses: Vec::new(),
            backed_up_count: None,
        };
        let used: BTreeSet<_> = view
            .accounts
            .iter()
            .map(|a| a.address.to_ascii_lowercase())
            .collect();
        for _ in 0..count {
            root.add(&branch)?;
            if used.contains(&root.addresses.last().ok_or(BAD)?.value.to_ascii_lowercase()) {
                return Err(DUPLICATE.into());
            }
        }
        self.default.get_or_insert(root.addresses[0].id);
        self.roots.push(root);
        Ok(())
    }

    fn change(&mut self, dir: &Path, view: &View, op: Change<'_>) -> Result<(), String> {
        let account = |id| view.accounts.iter().find(|a| a.id == id).ok_or(STALE);
        let active = |id| account(id).and_then(|a| if a.archived { Err(ARCHIVED) } else { Ok(a) });
        let app_name = |name: &str| {
            view.connections
                .iter()
                .find(|c| c.app == name)
                .map(|c| c.app.clone())
                .ok_or(STALE)
        };
        match op {
            Change::Create {
                label,
                path,
                passphrase,
            } => {
                let mut entropy = Zeroizing::new([0; 16]);
                OsRng.try_fill_bytes(&mut *entropy).map_err(|_| RNG)?;
                let name = checked_name(label)?;
                self.add_root(dir, view, &name, &*entropy, 1)?;
                backup::save(path, passphrase, &name, &*entropy, 1)?;
                self.roots.last_mut().ok_or(BAD)?.backed_up_count = Some(1);
            }
            Change::Import { label, phrase } => {
                let words = Mnemonic::parse_in(bip39::Language::English, phrase)
                    .map_err(|_| "Check the English recovery words and their order.")?;
                let entropy = Zeroizing::new(words.to_entropy());
                self.add_root(dir, view, label, &entropy, 1)?;
            }
            Change::Restore { path, passphrase } => {
                let (name, entropy, n) = backup::read(path, passphrase)?;
                self.add_root(dir, view, &name, &entropy, n)?;
                self.roots.last_mut().ok_or(BAD)?.backed_up_count = Some(n);
            }
            Change::Backup {
                wallet_id,
                path,
                passphrase,
            } => {
                let root = self
                    .roots
                    .iter_mut()
                    .find(|r| r.id == wallet_id)
                    .ok_or(STALE)?;
                backup::save(
                    path,
                    passphrase,
                    &root.label,
                    &root.entropy(dir)?,
                    root.addresses.len() as u32,
                )?;
                root.backed_up_count = Some(root.addresses.len() as u32);
            }
            Change::NewAddress(id) => {
                let root = self.roots.iter_mut().find(|r| r.id == id).ok_or(STALE)?;
                root.add(&branch(&root.entropy(dir)?)?)?;
                let addr = &root.addresses.last().ok_or(BAD)?.value;
                if view
                    .accounts
                    .iter()
                    .any(|a| a.address.eq_ignore_ascii_case(addr))
                {
                    return Err(DUPLICATE.into());
                }
            }
            Change::Default(id) => self.default = Some(active(id)?.id),
            Change::Archive(id) => {
                active(id)?;
                // Never promote the next account, including legacy same-kind duplicates.
                for c in view.connections.iter().filter(|c| c.account_id == Some(id)) {
                    self.bind(c.app.clone(), None);
                }
                if self.default == Some(id) {
                    self.default = None
                }
                self.archived.insert(id);
                self.archived_generation
                    .insert(id, self.revision.checked_add(1).ok_or(STALE)?);
            }
            Change::Unarchive(id) => {
                account(id)?;
                if self.archived.remove(&id) {
                    // Older archives may predate generation tracking.
                    self.archived_generation
                        .entry(id)
                        .or_insert(self.revision.checked_add(1).ok_or(STALE)?);
                }
            }
            Change::Connect(app, id) => {
                let address = active(id)?.address.clone();
                self.bind(app_name(app)?, Some(Binding { id, address }));
            }
            Change::Disconnect(app) => {
                self.bind(app_name(app)?, None);
            }
            Change::ConnectAntseed(app, id) => {
                if !is_antseed(app) {
                    return Err(STALE.into());
                }
                self.change(dir, view, Change::Connect(app, id))?;
                self.preferred_antseed = Some(app.to_owned());
            }
            Change::AntseedPayer(app, id) => {
                active(id)?;
                if !is_antseed(app)
                    || !view
                        .connections
                        .iter()
                        .any(|c| c.app == app && c.account_id == Some(id))
                {
                    return Err(STALE.into());
                }
                self.preferred_antseed = Some(app.to_owned());
            }
        }
        Ok(())
    }
}

impl Registry {
    /// Pin v1 compatibility exactly once. A later import cannot fill an empty slot.
    fn refresh(&mut self, store: &EncryptedCredentialStore) -> Result<bool, String> {
        if store.is_locked() {
            return Err(LOCKED.into());
        }
        let rows: Vec<_> = store
            .list_wallets()
            .into_iter()
            .filter(|w| eligible(w.kind))
            .collect();
        if self.legacy.as_ref() == Some(&rows) {
            return Ok(false);
        }
        if let Some(prior) = &self.legacy {
            // The store only appends. Never accept a truncated or substituted vault.
            let current: BTreeMap<_, _> = rows.iter().map(|r| (r.id, r)).collect();
            if prior.iter().any(|w| {
                !current
                    .get(&w.id)
                    .is_some_and(|r| r.address == w.address && r.kind == w.kind)
            }) {
                return Err(LOCKED.into());
            }
            self.revision = self.revision.checked_add(1).ok_or(STALE)?;
            self.legacy = Some(rows);
        } else {
            let before = self.project_rows(&rows, roles());
            let addresses: BTreeMap<_, _> =
                before.accounts.iter().map(|a| (a.id, &a.address)).collect();
            if addresses.len() != before.accounts.len() {
                return Err(BAD.into());
            }
            for c in &before.connections {
                if c.state == ConnectionState::Inherited {
                    let id = c.account_id.ok_or(BAD)?;
                    self.apps.insert(
                        c.app.clone(),
                        Some(Binding {
                            id,
                            address: addresses[&id].clone(),
                        }),
                    );
                    self.inherited.insert(c.app.clone());
                }
            }
            self.legacy = Some(rows);
            let after = self.project_rows(self.legacy.as_deref().ok_or(BAD)?, roles());
            if before.connections != after.connections || before.accounts != after.accounts {
                return Err(BAD.into());
            }
        }
        Ok(true)
    }

    fn save(&self, dir: &Path, check: &impl Fn() -> Result<(), String>) -> Result<(), String> {
        let raw = Zeroizing::new(serde_json::to_vec(self).map_err(|_| BAD)?);
        let mut sealed = V2.to_vec();
        sealed.extend(protect(dir, &raw, V2)?);
        if sealed.len() as u64 > LIMIT {
            return Err("Shared wallet storage is full.".into());
        }
        let verified = decode(dir, &sealed)?;
        if Zeroizing::new(serde_json::to_vec(&verified).map_err(|_| BAD)?) != raw {
            return Err(BAD.into());
        }
        let marker = dir.join(MARKER);
        let marked = marker.try_exists().map_err(|_| LOCKED)?;
        check()?;
        // Single authoritative commit. An interrupted marker write is repaired at next unlock.
        storage::write_owner_only_atomically(&dir.join(FILE), &sealed).map_err(|_| LOCKED)?;
        if !marked {
            storage::write_owner_only_atomically(&marker, b"v2").map_err(|_| LOCKED)?;
        }
        Ok(())
    }
}

fn update(
    dir: &Path,
    expected: Option<u64>,
    check: impl Fn() -> Result<(), String>,
    change: impl FnOnce(&mut Registry, &View) -> Result<bool, String>,
) -> Result<(), String> {
    check()?;
    let path = dir.join(FILE);
    storage::reject_symlink_path(&path).map_err(|_| LOCKED)?;
    storage::with_file_lock(&path, || -> std::io::Result<Result<(), String>> {
        Ok((|| {
            let mut reg = load(dir)?;
            let before_revision = reg.revision;
            if reg.legacy.is_none() {
                if crate::SpendLedger::open_readonly(Some(dir.join("spend-ledger.json")), 200)
                    .is_corrupted()
                {
                    return Err("Repair the spend history before updating wallet accounts.".into());
                }
                crate::wallet_access::WalletAccess::at(dir).check_saved_access()?;
                crate::openrouter_credits::OpenRouterCreditJournal::list_readonly(dir)?;
                crate::antseed_x402::read_pending_x402_topup_readonly(dir)?;
            }
            let refreshed = reg.refresh(&credentials(dir)?)?;
            if expected
                .is_some_and(|revision| revision != before_revision || revision != reg.revision)
            {
                // Persist a refreshed v2 projection without committing the unapproved edit so
                // the next read sees the new accounts and revision instead of looping on STALE.
                if refreshed && reg.revision != before_revision {
                    check()?;
                    reg.save(dir, &check)?;
                }
                return Err(STALE.into());
            }
            let view = reg.project_rows(reg.legacy.as_deref().ok_or(BAD)?, roles());
            let changed = change(&mut reg, &view)?;
            check()?;
            if changed {
                reg.revision = reg.revision.checked_add(1).ok_or(STALE)?;
            }
            if changed || refreshed || !dir.join(MARKER).try_exists().map_err(|_| LOCKED)? {
                reg.save(dir, &check)?;
            }
            Ok(())
        })())
    })
    .map_err(|_| LOCKED)?
}

/// Run only on authorized setup or unlock. No discovery from a read path.
pub fn prepare_on_unlock(dir: &Path, check: impl Fn() -> Result<(), String>) -> Result<(), String> {
    if !has_routing_state(dir)
        && !dir
            .join("credentials.enc")
            .try_exists()
            .map_err(|_| LOCKED)?
    {
        return Ok(());
    }
    update(dir, None, check, |_, _| Ok(false))
}

/// Freeze the original mapping before the first restored key is written.
pub(crate) fn before_restore(dir: &Path) -> Result<(), String> {
    update(dir, None, || Ok(()), |_, _| Ok(false))
}

/// Only the provider explicitly chosen during new wallet setup is connected.
/// Other roles, including any secondary consumer, stay as they were.
pub(crate) fn provider_created(dir: &Path, wallet: &VaultWalletSummary) -> Result<(), String> {
    let app = PROVIDERS
        .iter()
        .find(|(_, kind, _)| *kind == wallet.kind)
        .ok_or(BAD)?
        .0;
    update(
        dir,
        None,
        || Ok(()),
        |reg, view| {
            if view
                .connections
                .iter()
                .any(|c| c.app == app && c.state == ConnectionState::Unconfigured)
            {
                reg.change(dir, view, Change::Connect(app, wallet.id))?;
                return Ok(true);
            }
            Ok(false)
        },
    )
}

/// The caller supplies a fresh owner-presence and session check. Read and modify under
/// the same OS file lock and check again after any slow derivation or file picker.
pub fn apply(
    dir: &Path,
    revision: u64,
    op: Change<'_>,
    check: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    // Setup and restore already own the credentials lock. Never acquire it inside
    // the registry lock in the other direction.
    if matches!(op, Change::Connect(..) | Change::ConnectAntseed(..)) {
        check()?;
        if revision != load(dir)?.revision {
            return Err(STALE.into());
        }
        EncryptedCredentialStore::ensure_provider_store(dir).map_err(|_| LOCKED)?;
    }
    update(dir, Some(revision), &check, |reg, view| {
        reg.change(dir, view, op)?;
        Ok(true)
    })
}

/// Identity message from Tacit revision 7bacc0a, dapp/identity-message.js.
/// A V2 wallet signature grants control of all resulting notes. Never expose it
/// as a generic personal_sign request, a serializable response or an MCP method.
const TACIT_V2: &str = concat!(
    "Tacit v2 wallet\n\n",
    "Signing this creates the key of your Tacit v2 wallet, which holds your v2 funds. ",
    "Anyone who has this signature controls all of your v2 funds.\n\n",
    "Sign it only on the Tacit v2 wallet page of a Tacit app you trust, when you are opening your v2 wallet. ",
    "It is not the Tacit sign-in message: a page that asks for that one has no use for this one.\n\n",
    "network: mainnet\npurpose: tacit-v2-wallet-seed\nversion: 1"
);

pub fn tacit_signature(
    dir: &Path,
    account_id: Uuid,
    address: &str,
) -> Result<Zeroizing<[u8; 65]>, String> {
    let registry = load(dir)?;
    let store = credentials(dir)?;
    let view = registry.view(&store);
    let account = view
        .accounts
        .iter()
        .find(|a| a.id == account_id && a.address == address && !a.archived)
        .ok_or(STALE)?;
    let key = registry.key(dir, &store, account)?;
    if load(dir)?.revision != registry.revision {
        return Err(STALE.into());
    }
    crate::siwa_identity::sign_eip191(&key, TACIT_V2)
        .map(Zeroizing::new)
        .map_err(|_| BAD.into())
}

impl EncryptedCredentialStore {
    /// Resolve on each use, including long-lived Door instances. An explicit disconnect,
    /// missing signer, stale reference or corrupt registry cannot select a fallback.
    fn routed_account(&self, app: &str) -> Result<Option<(Registry, Account)>, String> {
        if self.is_locked() {
            return Err(LOCKED.into());
        }
        let dir = self.path().parent().ok_or(LOCKED)?;
        let registry = load(dir)?;
        let view = registry.project(self, roles().filter(|role| role.app == app));
        let Some(id) = view
            .connections
            .iter()
            .find(|c| c.app == app)
            .and_then(|c| c.account_id)
        else {
            return Ok(None);
        };
        let a = view
            .accounts
            .into_iter()
            .find(|a| a.id == id && !a.archived)
            .ok_or(STALE)?;
        Ok(Some((registry, a)))
    }

    /// One keyring read for the entire provider overview. Never combine accounts
    /// and connections from two revisions of the registry.
    pub fn connected_provider_addresses(
        &self,
    ) -> Result<std::collections::HashMap<WalletKind, String>, String> {
        if self.is_locked() {
            return Err(LOCKED.into());
        }
        let view = load(self.path().parent().ok_or(LOCKED)?)?.view(self);
        let by_id: BTreeMap<_, _> = view.accounts.iter().map(|a| (a.id, &a.address)).collect();
        let connected: BTreeMap<_, _> = view
            .connections
            .iter()
            .filter_map(|c| Some((c.app.as_str(), c.account_id?)))
            .collect();
        Ok(PROVIDERS
            .iter()
            .filter_map(|&(app, kind, _)| {
                let address = *by_id.get(connected.get(app)?)?;
                Some((kind, address.clone()))
            })
            .collect())
    }

    pub fn connected_address(&self, kind: WalletKind) -> Option<String> {
        self.address_for_app(PROVIDERS.iter().find(|(_, k, _)| *k == kind)?.0)
    }

    pub fn address_for_app(&self, app: &str) -> Option<String> {
        self.routed_account(app)
            .ok()
            .flatten()
            .map(|(_, a)| a.address)
    }

    pub fn connected_signer(&self, kind: WalletKind) -> Option<(String, WalletSigningKey)> {
        self.signer_for_app(PROVIDERS.iter().find(|(_, k, _)| *k == kind)?.0)
    }

    pub fn signer_for_app(&self, app: &str) -> Option<(String, WalletSigningKey)> {
        // Arc currently provides a public destination for quotes only.
        if app == "arc" {
            return None;
        }
        let (reg, a) = self.routed_account(app).ok().flatten()?;
        let dir = self.path().parent()?;
        let key = reg.key(dir, self, &a).ok()?;
        if load(dir).ok()?.revision != reg.revision {
            return None;
        }
        let raw = Zeroizing::new(key.to_bytes());
        let mut hex = Zeroizing::new(String::from("0x"));
        use std::fmt::Write;
        for b in raw.iter() {
            write!(&mut *hex, "{b:02x}").ok()?;
        }
        Some((a.address, hex))
    }
}
