//! A user-initiated unlock of earlier encrypted Mac data. Never accept an
//! alternate path from a model, and never transfer a spending delegation.
use crate::domains::legacy_chat_import::earlier_mac_key;
use crate::service::DesktopService;
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use cloak_core::security_profile::DoorRoute;
use cloak_core::state::{ConnectedAppPolicy, ConnectedAppRecord};
use cloak_core::storage::{
    HANDOFF_KEY_DOMAIN, SecretStore, phone_pairing_dir, read_bounded_regular_file_if_present,
    reject_symlink_path, write_owner_only_atomically,
};
use ring::{aead, hkdf};
use serde::Deserialize;
use std::path::Path;
use uuid::Uuid;
use zeroize::Zeroizing;

const APPS: &str = "agents";
const PAYMENTS: &str = "wallet/boundless-payments.sealed";
const PHONE: &str = "phone-handoff.sealed";
const PHONE_CONTEXT: &[u8] = b"cloak-phone-handoff-v1";
const LOCKED: &str = "Couldn’t unlock earlier data. Use the original Mac account and keychain.";
const BAD_RULES: &str = "Couldn’t read the old app rules. Earlier connections remain inactive.";

fn needs_apps(dir: &Path) -> bool {
    dir.join(APPS).is_file() && !dir.join("connected-apps.json").try_exists().unwrap_or(true)
}

fn needs_phone(dir: &Path) -> bool {
    let original = phone_pairing_dir(dir);
    original != dir
        && !original
            .join("phone-handoff.key")
            .try_exists()
            .unwrap_or(true)
}

pub(crate) fn has_archive(dir: &Path) -> bool {
    needs_apps(dir) || dir.join(PAYMENTS).is_file() || needs_phone(dir)
}

fn open_record(
    path: &Path,
    key: &[u8],
    alg: &'static aead::Algorithm,
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>, String> {
    reject_symlink_path(path).map_err(|_| LOCKED)?;
    let mut record = Zeroizing::new(
        read_bounded_regular_file_if_present(path, 32 << 20, "earlier data")
            .map_err(|_| LOCKED)?
            .ok_or(LOCKED)?,
    );
    let (nonce, sealed) = record.split_at_mut_checked(aead::NONCE_LEN).ok_or(LOCKED)?;
    let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| LOCKED)?;
    let cipher = aead::LessSafeKey::new(aead::UnboundKey::new(alg, key).map_err(|_| LOCKED)?);
    let plain = cipher
        .open_in_place(nonce, aead::Aad::from(aad), sealed)
        .map_err(|_| LOCKED)?;
    Ok(Zeroizing::new(plain.to_vec()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MacApp {
    id: Uuid,
    name: String,
    fingerprint: String,
    added: f64,
    last_used: Option<f64>,
    #[serde(default)]
    requests: u64,
    #[serde(default)]
    policy: serde_json::Map<String, serde_json::Value>,
}

fn swift_date(seconds: f64) -> Result<DateTime<Utc>, String> {
    DateTime::from_timestamp_millis(((seconds + 978_307_200.0) * 1000.) as i64)
        .ok_or_else(|| BAD_RULES.into())
}

fn route(text: &serde_json::Value) -> Result<DoorRoute, String> {
    text.as_str()
        .and_then(DoorRoute::from_cli_slug)
        .ok_or_else(|| BAD_RULES.into())
}

impl MacApp {
    fn paused(mut self) -> Result<ConnectedAppRecord, String> {
        let fp: [u8; 32] = STANDARD
            .decode(self.fingerprint)
            .map_err(|_| BAD_RULES)?
            .try_into()
            .map_err(|_| BAD_RULES)?;
        let selected = self
            .policy
            .remove("route")
            .as_ref()
            .map(route)
            .transpose()?;
        let alternatives = self.policy.remove("allowedAlternatives");
        let alternatives = alternatives
            .as_ref()
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .map(route)
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(project) = self.policy.remove("projectID") {
            self.policy.insert("projectId".into(), project);
        }
        let review = self.policy.contains_key("gatewayPermissionOverride")
            || self.policy.contains_key("tempoAllowance");
        self.policy.insert("isPaused".into(), true.into());
        let mut policy: ConnectedAppPolicy =
            serde_json::from_value(self.policy.into()).map_err(|_| BAD_RULES)?;
        policy.route = selected;
        policy.allowed_alternatives = alternatives;
        // A review override or pre-approved balance cannot be translated to a
        // broader grant. Resume these apps locally until the owner selects a route.
        if review {
            policy.local_only = true;
            policy.allowed_alternatives.clear();
        }
        Ok(ConnectedAppRecord {
            id: self.id,
            name: self.name,
            added_at: swift_date(self.added)?,
            key_sha256_hex: hex::encode(fp),
            cli_tool: None,
            requests: self.requests,
            last_used: self.last_used.map(swift_date).transpose()?,
            policy,
        })
    }
}

fn restore_phone(dir: &Path, key: &[u8]) -> Result<(), String> {
    let folder = phone_pairing_dir(dir);
    let path = folder.join("phone-handoff.key");
    let expand = hkdf::Salt::new(hkdf::HKDF_SHA256, &[]).extract(key);
    let mut device_key = Zeroizing::new([0_u8; 32]);
    expand
        .expand(&[PHONE_CONTEXT], hkdf::HKDF_SHA256)
        .map_err(|_| LOCKED)?
        .fill(device_key.as_mut())
        .map_err(|_| LOCKED)?;
    // Authenticate the existing store before sealing a key. Leave the phone
    // database and its TLS identity in place. Do not start a network listener.
    open_record(
        &folder.join(PHONE),
        device_key.as_ref(),
        &aead::AES_256_GCM,
        PHONE_CONTEXT,
    )?;
    let sealed = SecretStore::new(&folder)
        .protect(device_key.as_ref(), HANDOFF_KEY_DOMAIN)
        .map_err(|_| "Couldn’t protect the previous phone pairing.")?;
    if needs_phone(dir) && folder == dir.join("conversations") {
        write_owner_only_atomically(&path, &sealed)
            .map_err(|_| "Couldn’t save the phone pairing.")?;
    }
    Ok(())
}

impl DesktopService {
    pub fn mac_archive_available(&self) -> bool {
        let g = self.inner.lock().expect("service lock");
        g.mac_archive_available && !g.meta.mac_archive_restored
    }

    pub fn restore_mac_archive(&self, generation: u64, dev: bool) -> Result<(), String> {
        self.check_wiring_session(generation)?;
        let root = self.data_dir();
        if !self.mac_archive_available() || !has_archive(&root) {
            return Ok(());
        }
        let key = earlier_mac_key(dev || root != cloak_core::storage::default_data_dir())?;
        self.check_wiring_session(generation)?;
        let apps = if needs_apps(&root) {
            let json = open_record(
                &root.join(APPS),
                key.as_ref(),
                &aead::CHACHA20_POLY1305,
                b"agents",
            )?;
            serde_json::from_slice::<Vec<MacApp>>(&json)
                .map_err(|_| BAD_RULES)?
                .into_iter()
                .map(MacApp::paused)
                .collect::<Result<Vec<_>, _>>()?
        } else {
            Vec::new()
        };
        let payments = root.join(PAYMENTS);
        let journal = payments
            .try_exists()
            .map_err(|_| LOCKED)?
            .then(|| {
                open_record(
                    &payments,
                    key.as_ref(),
                    &aead::CHACHA20_POLY1305,
                    b"Cloak.Boundless.x402.receipts.v1",
                )
            })
            .transpose()?;
        self.restore_mac_connections(generation, apps, journal.as_ref().map(|p| p.as_slice()))?;
        if needs_phone(&root) {
            self.check_wiring_session(generation)?;
            restore_phone(&root, key.as_ref())?;
        }
        let mut g = self.inner.lock().expect("service lock");
        if g.meta.locked || g.meta.service_generation != generation {
            return Err("Reopen Archive after unlocking Cloak.".into());
        }
        let mut meta = g.meta.clone();
        meta.mac_archive_restored = true;
        g.ledger
            .save_meta(&meta)
            .map_err(|_| "Couldn’t remember the restore. Retry safely.")?;
        g.meta = meta;
        Ok(())
    }
}
