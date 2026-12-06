//! Encrypted owner-only state file (`v2` AEAD with AAD + opaque HMAC-keyed filenames
//! and opaque HMAC-keyed in-flight broadcast recovery rows; reads legacy `v1` files).

use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use alloy::primitives::Address;
use hmac::{Hmac, Mac};
use kohaku_railgun::crypto::keys::{ByteKey, ViewingKey};
use rand::{TryRng, rngs::SysRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{
    network::Checkpoint,
    protocol::{Action, ActivityEntry, BroadcastMode, Failure, PoolStatsSnapshot, Snapshot},
};

type HmacSha256 = Hmac<Sha256>;

const NONCE_LENGTH: usize = 12;
const V2_MAGIC: &[u8; 4] = b"CSW2";

#[derive(Clone, Serialize, Deserialize)]
pub struct Token {
    pub symbol: String,
    pub decimals: u8,
}

/// Encrypted in-flight gasless broadcast record keyed by an opaque HMAC tag.
/// Stores committed input nullifiers so alternate-broadcaster retries enforce
/// on-chain mutual exclusion and never double-pay across crashes or restarts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryRow {
    pub action: Action,
    pub mode: BroadcastMode,
    pub tree: u32,
    pub nullifiers: Vec<String>,
    pub broadcaster_url: Option<String>,
    pub fee_cap: Option<String>,
    pub created_at_unix: u64,
}

/// Persisted record of a single-use Private AI funding ephemeral HD address so
/// any leftover or interrupted funds can be inspected and swept strictly back
/// into the user's shielded `0zk` pool (never to the main public EOA).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EphemeralVaultRecord {
    pub address_index: u32,
    pub ephemeral_address: String,
    pub target: String,
    pub destination_chain_id: u64,
    pub token_symbol: String,
    pub funded_amount_decimal: String,
    pub quote_sha256: String,
    pub funding_tx_hash: String,
    #[serde(default)]
    pub destination_deposit_address: Option<String>,
    #[serde(default)]
    pub activation_tx_hash: Option<String>,
    #[serde(default)]
    pub activation_status: Option<String>,
    pub created_at_unix: i64,
    /// `"funded"`, `"activated"`, or `"swept"`.
    pub status: String,
    #[serde(default)]
    pub sweep_tx_hash: Option<String>,
}

/// Persisted record of an experimental Phase 5 EIP-8288 / Daisugi / leanPCS submission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeanPcsSubmissionRecord {
    pub profile_id: String,
    pub spec_digest_hex: String,
    pub deps_hash_hex: String,
    pub canonical_signing_hash_hex: String,
    pub lifecycle_stage: String,
    pub receipt_id: Option<String>,
    pub created_at_unix: i64,
}

fn default_true() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
pub struct Saved {
    pub checkpoint: Checkpoint,
    pub snapshot: Snapshot,
    pub tokens: BTreeMap<Address, Token>,
    /// Opaque HMAC-keyed recovery rows for crash-safe double-payment protection.
    #[serde(default)]
    pub recovery_rows: BTreeMap<String, RecoveryRow>,
    /// Locally encrypted activity timeline (Phase 2A/2B `activity_history`).
    #[serde(default)]
    pub activity_history: Vec<ActivityEntry>,
    /// Monotonic derivation index for single-use Private AI ephemeral addresses.
    #[serde(default)]
    pub next_ephemeral_index: u32,
    /// Lowercase `0x...` ephemeral funding addresses already consumed (never reused).
    #[serde(default)]
    pub used_ephemeral_addresses: Vec<String>,
    /// Exact SHA-256 digests of already-executed swap & Private AI funding quotes (never replayed).
    #[serde(default)]
    pub consumed_quote_hashes: Vec<String>,
    /// Encrypted ledger of one-time Private AI ephemeral vaults for stranded-funds recovery.
    #[serde(default)]
    pub ephemeral_vaults: Vec<EphemeralVaultRecord>,
    /// Last live on-chain scanned RAILGUN pool denomination snapshot.
    #[serde(default)]
    pub cached_pool_stats: Option<PoolStatsSnapshot>,
    /// Phase 5 experimental EIP-8288 / Daisugi / leanPCS submission records.
    #[serde(default)]
    pub lean_pcs_submissions: Vec<LeanPcsSubmissionRecord>,
    /// Atomic pre-sign reservation counters for stateful/few-time PQ test schemes.
    #[serde(default)]
    pub pq_key_reservations: BTreeMap<String, u64>,
    /// Recovery completeness flag (Privacy Pools fail-closed invariant).
    #[serde(default = "default_true")]
    pub recovery_complete: bool,
}

pub struct StateFile {
    /// Opaque HMAC-derived v2 state path (`<opaque-tag>.state2`).
    path: PathBuf,
    /// Optional legacy v1 state path (`<walletID>-<chain>.state`) read-only fallback.
    legacy_path: Option<PathBuf>,
    aad: Vec<u8>,
    enc_key: Zeroizing<[u8; 32]>,
    mac_key: Zeroizing<[u8; 32]>,
}

impl StateFile {
    /// Creates an owner-only state file with opaque HMAC-keyed path and domain-separated
    /// encryption & MAC keys derived from the viewing key.
    pub fn new(
        directory: &Path,
        legacy_name: &str,
        chain_id: u64,
        instance: Option<&str>,
        viewing: &ViewingKey,
    ) -> Self {
        let enc_key = derive_key(b"cloak shielded wallet state v1", viewing);
        let mac_key = derive_key(b"cloak shielded wallet hmac v2", viewing);
        let tag = opaque_tag(&mac_key, chain_id, instance.unwrap_or("mainnet"));
        let filename = if instance.is_some() {
            format!("tc-{tag}.state2")
        } else {
            format!("{tag}.state2")
        };
        let path = directory.join(filename);
        let legacy_path = Some(directory.join(legacy_name));
        let aad = format!("cloak-shielded-state-v2:{chain_id}:{tag}").into_bytes();
        Self {
            path,
            legacy_path,
            aad,
            enc_key,
            mac_key,
        }
    }

    /// Computes an opaque HMAC-SHA256 key for a recovery row so row identifiers
    /// leak neither nullifiers nor transaction metadata.
    pub fn recovery_row_key(&self, tree: u32, nullifiers: &[String]) -> String {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(self.mac_key.as_slice())
            .expect("HMAC accepts 32-byte key");
        mac.update(b"cloak-recovery-row-v1:");
        mac.update(&tree.to_be_bytes());
        for nf in nullifiers {
            mac.update(b":");
            mac.update(nf.as_bytes());
        }
        hex::encode(&mac.finalize().into_bytes()[..16])
    }

    /// Loads v2 state (falling back read-only to legacy v1 state if v2 does not exist yet).
    pub fn load(&self) -> Result<Option<Saved>, Failure> {
        match fs::read(&self.path) {
            Ok(sealed) => return self.decrypt_v2(&sealed),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(Failure::state_unreadable("state read")),
        }
        if let Some(legacy) = &self.legacy_path {
            match fs::read(legacy) {
                Ok(sealed) => return self.decrypt_v1(&sealed),
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
                Err(_) => return Err(Failure::state_unreadable("legacy state read")),
            }
        }
        Ok(None)
    }

    /// Writes v2 AEAD state atomically (`0o600`, `fsync`, atomic rename, directory `fsync`).
    pub fn save(&self, saved: &Saved) -> Result<(), Failure> {
        let unsaved = |_| Failure::internal("state write");
        let plain = Zeroizing::new(
            rmp_serde::to_vec_named(saved).map_err(|_| Failure::internal("state encode"))?,
        );
        let mut nonce = [0u8; NONCE_LENGTH];
        SysRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| Failure::internal("random"))?;
        let ciphertext = self
            .cipher()
            .encrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: plain.as_slice(),
                    aad: &self.aad,
                },
            )
            .map_err(|_| Failure::internal("state encrypt"))?;

        let mut temporary = self.path.clone().into_os_string();
        temporary.push(".tmp");
        let temporary = PathBuf::from(temporary);
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(unsaved)?;
        file.write_all(V2_MAGIC).map_err(unsaved)?;
        file.write_all(&nonce).map_err(unsaved)?;
        file.write_all(&ciphertext).map_err(unsaved)?;
        file.sync_all().map_err(unsaved)?;
        fs::rename(&temporary, &self.path).map_err(unsaved)?;
        if let Some(folder) = self.path.parent() {
            File::open(folder)
                .and_then(|folder| folder.sync_all())
                .map_err(unsaved)?;
        }
        // Clean up legacy v1 file once v2 is durably on disk.
        if let Some(legacy) = &self.legacy_path
            && legacy != &self.path
        {
            let _ = fs::remove_file(legacy);
        }
        Ok(())
    }

    fn decrypt_v2(&self, sealed: &[u8]) -> Result<Option<Saved>, Failure> {
        if sealed.len() < V2_MAGIC.len() + NONCE_LENGTH || &sealed[..4] != V2_MAGIC {
            return Err(Failure::state_unreadable("state header"));
        }
        let (nonce, ciphertext) = sealed[4..].split_at(NONCE_LENGTH);
        let nonce: [u8; NONCE_LENGTH] = nonce.try_into().expect("split at the nonce length");
        let plain = Zeroizing::new(
            self.cipher()
                .decrypt(
                    &Nonce::from(nonce),
                    Payload {
                        msg: ciphertext,
                        aad: &self.aad,
                    },
                )
                .map_err(|_| Failure::state_unreadable("state decrypt"))?,
        );
        rmp_serde::from_slice(&plain)
            .map(Some)
            .map_err(|_| Failure::state_unreadable("state decode"))
    }

    fn decrypt_v1(&self, sealed: &[u8]) -> Result<Option<Saved>, Failure> {
        if sealed.len() < NONCE_LENGTH {
            return Err(Failure::state_unreadable("state length"));
        }
        let (nonce, ciphertext) = sealed.split_at(NONCE_LENGTH);
        let nonce: [u8; NONCE_LENGTH] = nonce.try_into().expect("split at the nonce length");
        let plain = Zeroizing::new(
            self.cipher()
                .decrypt(&Nonce::from(nonce), ciphertext)
                .map_err(|_| Failure::state_unreadable("state decrypt"))?,
        );
        rmp_serde::from_slice(&plain)
            .map(Some)
            .map_err(|_| Failure::state_unreadable("state decode"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Actively inspects the on-disk `.state2` file for `CSW2` AEAD magic header,
    /// `0o600` owner-only permissions, `0o700` parent directory permissions, and
    /// opaque filename hygiene (never exposing raw `0zk`/`0x` wallet IDs).
    pub fn audit_storage(&self) -> (bool, String, bool) {
        let filename = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let opaque_ok =
            filename.ends_with(".state2") && !filename.contains("0zk") && !filename.contains("0x");
        let dir_ok = self
            .path
            .parent()
            .and_then(|p| fs::metadata(p).ok())
            .is_some_and(|m| (m.permissions().mode() & 0o777) == 0o700);
        let Ok(meta) = fs::metadata(&self.path) else {
            return (false, "unsaved".to_owned(), opaque_ok && dir_ok);
        };
        let mode = meta.permissions().mode() & 0o777;
        let perms = format!("0{mode:03o}");
        let magic_ok = fs::read(&self.path)
            .map(|b| b.len() > V2_MAGIC.len() + NONCE_LENGTH && &b[..4] == V2_MAGIC)
            .unwrap_or(false);
        (magic_ok && mode == 0o600 && dir_ok, perms, opaque_ok)
    }

    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new_from_slice(self.enc_key.as_slice()).expect("the key is 32 bytes")
    }
}

fn derive_key(label: &[u8], viewing: &ViewingKey) -> Zeroizing<[u8; 32]> {
    let mut hash = Sha256::new();
    hash.update(label);
    hash.update(viewing.as_bytes());
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&hash.finalize());
    key
}

fn opaque_tag(mac_key: &[u8; 32], chain_id: u64, instance: &str) -> String {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(mac_key).expect("HMAC accepts 32-byte key");
    mac.update(b"cloak-state-file-v2:");
    mac.update(&chain_id.to_be_bytes());
    mac.update(b":");
    mac.update(instance.as_bytes());
    hex::encode(&mac.finalize().into_bytes()[..16])
}

/// Creates the folder and enforces strict `0o700` owner-only permissions.
pub fn prepare_folder(folder: &Path) -> Result<(), Failure> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .map_err(|_| {
            Failure::new(
                crate::protocol::Code::Internal,
                "The wallet folder could not be created.",
                "state folder",
            )
        })?;
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).map_err(|_| {
        Failure::new(
            crate::protocol::Code::Internal,
            "The wallet folder permissions could not be secured.",
            "state chmod",
        )
    })?;
    Ok(())
}

/// Removes state files left by earlier test-chain instances.
pub fn remove_other_instances(
    folder: &Path,
    legacy_prefix: &str,
    keep_legacy: &str,
    keep_v2: &Path,
) -> Result<(), Failure> {
    let entries = fs::read_dir(folder).map_err(|_| Failure::internal("state folder"))?;
    let keep_v2_name = keep_v2.file_name().and_then(|n| n.to_str());
    for entry in entries {
        let name = entry
            .map_err(|_| Failure::internal("state folder"))?
            .file_name();
        let Some(name) = name.to_str() else { continue };
        let is_old_legacy =
            name.starts_with(legacy_prefix) && name.ends_with(".state") && name != keep_legacy;
        let is_old_v2 =
            name.starts_with("tc-") && name.ends_with(".state2") && Some(name) != keep_v2_name;
        if is_old_legacy || is_old_v2 {
            fs::remove_file(folder.join(name)).map_err(|_| Failure::internal("old state"))?;
        }
    }
    Ok(())
}
