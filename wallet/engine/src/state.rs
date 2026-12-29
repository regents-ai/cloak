//! Encrypted owner-only state file (`v2` AEAD with AAD + opaque HMAC-keyed filenames
//! and opaque HMAC-keyed in-flight broadcast recovery rows; reads legacy `v1` files),
//! plus shared `csw2` AEAD/HMAC/owner-only filesystem primitives used across all vaults.

use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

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
    protocol::{Action, ActivityEntry, BroadcastMode, Code, Failure, PoolStatsSnapshot, Snapshot},
};

type HmacSha256 = Hmac<Sha256>;

/// Shared owner-only `CSW2` AEAD+AAD & HMAC helpers reused by `StateFile`,
/// `LeanSphincsKeystore`, `PqTxJournal`, and `PrivacyPoolsVaultStore`.
pub(crate) mod csw2 {
    use super::*;

    pub const MAGIC: &[u8; 4] = b"CSW2";
    pub const NONCE_LEN: usize = 12;

    pub fn prepare_owner_dir(dir: &Path, place: &'static str) -> Result<(), Failure> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        builder.mode(0o700);
        builder.create(dir).map_err(|_| Failure::internal(place))?;
        #[cfg(unix)]
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|_| Failure::internal(place))?;
        Ok(())
    }

    pub fn derive_hmac_domain_key(secret_key: &[u8; 32], domain: &[u8]) -> Zeroizing<[u8; 32]> {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(secret_key).expect("32-byte HMAC key");
        mac.update(domain);
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&mac.finalize().into_bytes());
        key
    }

    pub fn hmac_tag(mac_key: &[u8; 32], domain: &[u8], payload: &[u8]) -> String {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(mac_key).expect("32-byte HMAC key");
        mac.update(domain);
        mac.update(b":");
        mac.update(payload);
        hex::encode(&mac.finalize().into_bytes()[..16])
    }

    pub fn encrypt<T: Serialize>(
        enc_key: &[u8; 32],
        aad: &[u8],
        value: &T,
        place: &'static str,
    ) -> Result<Vec<u8>, Failure> {
        let plain =
            Zeroizing::new(rmp_serde::to_vec_named(value).map_err(|_| Failure::internal(place))?);
        let mut nonce = [0u8; NONCE_LEN];
        SysRng
            .try_fill_bytes(&mut nonce)
            .map_err(|_| Failure::internal(place))?;
        let cipher = Aes256Gcm::new_from_slice(enc_key).expect("32-byte AES-256 key");
        let ciphertext = cipher
            .encrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: plain.as_slice(),
                    aad,
                },
            )
            .map_err(|_| Failure::internal(place))?;
        let mut out = Vec::with_capacity(MAGIC.len() + NONCE_LEN + ciphertext.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    pub fn decrypt_raw<T: for<'de> Deserialize<'de>>(
        enc_key: &[u8; 32],
        aad: &[u8],
        nonce_and_ct: &[u8],
        place: &'static str,
    ) -> Result<T, Failure> {
        if nonce_and_ct.len() < NONCE_LEN {
            return Err(Failure::state_unreadable(place));
        }
        let (nonce, ciphertext) = nonce_and_ct.split_at(NONCE_LEN);
        let nonce: [u8; NONCE_LEN] = nonce.try_into().expect("12-byte nonce");
        let cipher = Aes256Gcm::new_from_slice(enc_key).expect("32-byte AES-256 key");
        let plain = Zeroizing::new(
            cipher
                .decrypt(&Nonce::from(nonce), Payload { msg: ciphertext, aad })
                .map_err(|_| Failure::state_unreadable(place))?,
        );
        rmp_serde::from_slice(&plain).map_err(|_| Failure::state_unreadable(place))
    }

    pub fn decrypt<T: for<'de> Deserialize<'de>>(
        enc_key: &[u8; 32],
        aad: &[u8],
        sealed: &[u8],
        place: &'static str,
    ) -> Result<T, Failure> {
        if sealed.len() <= MAGIC.len() + NONCE_LEN || &sealed[..4] != MAGIC {
            return Err(Failure::state_unreadable(place));
        }
        decrypt_raw(enc_key, aad, &sealed[4..], place)
    }

    pub fn write_atomic(path: &Path, sealed: &[u8], place: &'static str) -> Result<(), Failure> {
        let mut tmp = path.as_os_str().to_os_string();
        tmp.push(".tmp");
        let tmp_path = PathBuf::from(tmp);
        let _ = fs::remove_file(&tmp_path);
        {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            opts.mode(0o600);
            let mut file = opts.open(&tmp_path).map_err(|_| Failure::internal(place))?;
            #[cfg(unix)]
            file.set_permissions(fs::Permissions::from_mode(0o600)).map_err(|_| Failure::internal(place))?;
            file.write_all(sealed).map_err(|_| Failure::internal(place))?;
            file.sync_all().map_err(|_| Failure::internal(place))?;
        }
        fs::rename(&tmp_path, path).map_err(|_| Failure::internal(place))?;
        #[cfg(unix)]
        if let Some(parent) = path.parent() {
            File::open(parent).and_then(|dir| dir.sync_all()).map_err(|_| Failure::internal(place))?;
        }
        Ok(())
    }

    pub fn load_optional<T: for<'de> Deserialize<'de>>(
        path: &Path,
        enc_key: &[u8; 32],
        aad: &[u8],
        place: &'static str,
    ) -> Result<Option<T>, Failure> {
        match fs::read(path) {
            Ok(bytes) => decrypt(enc_key, aad, &bytes, place).map(Some),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(_) => Err(Failure::state_unreadable(place)),
        }
    }

    pub fn audit_file(path: &Path, required_prefix: Option<&str>) -> (bool, String, bool) {
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let prefix_ok = required_prefix.is_none_or(|p| filename.starts_with(p));
        let opaque_ok = prefix_ok
            && filename.ends_with(".state2")
            && !filename.contains("0zk")
            && !filename.contains("0x");
        #[cfg(unix)]
        let dir_ok = path
            .parent()
            .and_then(|p| fs::metadata(p).ok())
            .is_some_and(|m| (m.permissions().mode() & 0o777) == 0o700);
        #[cfg(not(unix))]
        let dir_ok = path.parent().is_some_and(Path::is_dir);
        let Ok(meta) = fs::metadata(path) else {
            return (false, "unsaved".to_owned(), opaque_ok && dir_ok);
        };
        #[cfg(unix)]
        let (perms_ok, perms) = {
            let mode = meta.permissions().mode() & 0o777;
            (mode == 0o600, format!("0{mode:03o}"))
        };
        #[cfg(not(unix))]
        let (perms_ok, perms) = (meta.is_file(), "0600".to_owned());
        let mut header = [0u8; MAGIC.len() + NONCE_LEN + 1];
        let magic_ok = File::open(path)
            .and_then(|mut f| f.read_exact(&mut header))
            .is_ok_and(|()| &header[..MAGIC.len()] == MAGIC);
        (magic_ok && perms_ok && dir_ok, perms, opaque_ok)
    }

    /// Reusable owner-only encrypted CSW2 vault file handle shared by Privacy Pools & PQ stores.
    pub struct SealedVaultFile {
        path: PathBuf,
        aad: Vec<u8>,
        enc_key: Zeroizing<[u8; 32]>,
        mac_key: Zeroizing<[u8; 32]>,
        place: &'static str,
    }

    impl SealedVaultFile {
        #[allow(clippy::too_many_arguments)]
        pub fn open(
            directory: &Path,
            chain_id: u64,
            vault_secret_key: &[u8; 32],
            enc_domain: &[u8],
            mac_domain: &[u8],
            file_tag_domain: &[u8],
            file_prefix: &str,
            aad_prefix: &str,
            place: &'static str,
        ) -> Result<Self, Failure> {
            prepare_owner_dir(directory, place)?;
            let enc_key = derive_hmac_domain_key(vault_secret_key, enc_domain);
            let mac_key = derive_hmac_domain_key(vault_secret_key, mac_domain);
            let tag = hmac_tag(&mac_key, file_tag_domain, &chain_id.to_be_bytes());
            Ok(Self {
                path: directory.join(format!("{file_prefix}{tag}.state2")),
                aad: format!("{aad_prefix}:{chain_id}:{tag}").into_bytes(),
                enc_key,
                mac_key,
                place,
            })
        }

        pub fn path(&self) -> &Path { &self.path }
        pub fn tag(&self, domain: &[u8], payload: &[u8]) -> String { hmac_tag(&self.mac_key, domain, payload) }
        pub fn encrypt<T: Serialize>(&self, value: &T) -> Result<Vec<u8>, Failure> { encrypt(&self.enc_key, &self.aad, value, self.place) }
        pub fn decrypt<T: for<'de> Deserialize<'de>>(&self, sealed: &[u8]) -> Result<T, Failure> { decrypt(&self.enc_key, &self.aad, sealed, self.place) }
        pub fn write_raw(&self, sealed: &[u8]) -> Result<(), Failure> { write_atomic(&self.path, sealed, self.place) }
        pub fn save<T: Serialize>(&self, value: &T) -> Result<(), Failure> { self.write_raw(&self.encrypt(value)?) }
        pub fn load<T: for<'de> Deserialize<'de>>(&self) -> Result<Option<T>, Failure> { load_optional(&self.path, &self.enc_key, &self.aad, self.place) }
        pub fn audit(&self, required_prefix: Option<&str>) -> (bool, String, bool) { audit_file(&self.path, required_prefix) }
    }
}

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
    /// Pre-computed canonical tx hash persisted BEFORE network submission so crash recovery
    /// and builder hash-mismatch checks can verify on-chain state deterministically.
    #[serde(default)]
    pub expected_tx_hash: Option<String>,
    #[serde(default)] pub nonce: Option<u64>,
    #[serde(default)] pub priority_fee: Option<u128>,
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
    /// `"allocated_unfunded"`, `"funded"`, `"activated"`, or `"swept"`.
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

#[derive(Serialize, Deserialize)]
pub struct Saved {
    pub checkpoint: Checkpoint,
    pub snapshot: Snapshot,
    pub tokens: BTreeMap<Address, Token>,
    #[serde(default)]
    pub recovery_rows: BTreeMap<String, RecoveryRow>,
    #[serde(default)]
    pub activity_history: Vec<ActivityEntry>,
    #[serde(default)]
    pub next_ephemeral_index: u32,
    #[serde(default)]
    pub used_ephemeral_addresses: Vec<String>,
    #[serde(default)]
    pub consumed_quote_hashes: Vec<String>,
    #[serde(default)]
    pub ephemeral_vaults: Vec<EphemeralVaultRecord>,
    #[serde(default)]
    pub cached_pool_stats: Option<PoolStatsSnapshot>,
    #[serde(default)]
    pub lean_pcs_submissions: Vec<LeanPcsSubmissionRecord>,
    #[serde(default)]
    pub pq_key_reservations: BTreeMap<String, u64>,
    #[serde(default = "crate::clear_sign::default_true")]
    pub recovery_complete: bool,
    /// True when a mid-sync checkpoint was saved without a matching up-to-date `snapshot`.
    #[serde(default)]
    pub snapshot_stale: bool,
    /// Encrypted ERC-5564 stealth scan start block (stored inside CSW2, never as a plaintext dotfile).
    #[serde(default)]
    pub stealth_start_block: Option<u64>,
}

pub struct StateFile {
    path: PathBuf,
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
        if let Some(saved) = csw2::load_optional(&self.path, &self.enc_key, &self.aad, "state")? {
            return Ok(Some(saved));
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
        let sealed = csw2::encrypt(&self.enc_key, &self.aad, saved, "state write")?;
        csw2::write_atomic(&self.path, &sealed, "state write")?;
        if let Some(legacy) = &self.legacy_path
            && legacy != &self.path
        {
            let _ = fs::remove_file(legacy);
        }
        Ok(())
    }

    fn decrypt_v1(&self, sealed: &[u8]) -> Result<Option<Saved>, Failure> {
        csw2::decrypt_raw(&self.enc_key, b"", sealed, "state decrypt").map(Some)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn audit_storage(&self) -> (bool, String, bool) {
        csw2::audit_file(&self.path, None)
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
    let mut payload = Vec::with_capacity(9 + instance.len());
    payload.extend_from_slice(&chain_id.to_be_bytes());
    payload.push(b':');
    payload.extend_from_slice(instance.as_bytes());
    csw2::hmac_tag(mac_key, b"cloak-state-file-v2", &payload)
}

/// Creates the folder and enforces strict `0o700` owner-only permissions on Unix.
pub fn prepare_folder(folder: &Path) -> Result<(), Failure> {
    csw2::prepare_owner_dir(folder, "state folder")
        .map_err(|_| Failure::new(Code::Internal, "The wallet folder could not be created.", "state folder"))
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
