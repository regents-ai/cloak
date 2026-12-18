//! Lossless, non-destructive, resumable legacy migrator across macOS, Windows, and Linux
//! (PRD Rev 1 §11.2).
//!
//! Guarantees:
//! - Read-only dry-run inventory touches zero bytes on the source store.
//! - Never generates a replacement key over an unreadable or locked store.
//! - Rejects overlapping (`source_dir` / `target_root`) paths and missing source stores.
//! - Uses OS-released advisory locks (`std::fs::File::try_lock`) so a crash/SIGKILL never
//!   permanently bricks resume or rollback.
//! - Verifies full SHA-256 content hashes before and after staging, re-verifies every
//!   previously completed staged file on resume, and preserves generational rollback snapshots
//!   plus prior `active-store-pointer.kv.prev` backups.
//! - Never duplicates local model weights, never exports wallet secrets, and never rolls back
//!   real spend ledgers, approval nonces, or completed key rotations.

use crate::{PlatformError, SecretVault, base64_encode, now_unix_secs, sha256_bytes, sha256_hex};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const MIGRATION_SCHEMA_VERSION: u32 = 1;
const NO_PREVIOUS_POINTER: &str = "none\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyKeychainEntrySpec {
    pub id: &'static str,
    pub service: &'static str,
    pub account: &'static str,
    pub category: &'static str,
    pub sensitive_wallet: bool,
}

const fn kc(
    id: &'static str,
    service: &'static str,
    account: &'static str,
    category: &'static str,
    sensitive_wallet: bool,
) -> LegacyKeychainEntrySpec {
    LegacyKeychainEntrySpec {
        id,
        service,
        account,
        category,
        sensitive_wallet,
    }
}

pub const MACOS_CONVERSATION_KEYCHAIN: LegacyKeychainEntrySpec = kc(
    "conversations_key",
    "sh.regents.cloak.conversations",
    "conversations",
    "Chat History",
    false,
);

const fn provider(id: &'static str, service: &'static str) -> LegacyKeychainEntrySpec {
    kc(id, service, id, "Cloud Provider", false)
}

const fn operating_wallet(id: &'static str, service: &'static str) -> LegacyKeychainEntrySpec {
    kc(id, service, "", "Operating EVM Wallet", true)
}

/// Exact 14 macOS provider Keychain services from `app/Sources/CloakChat/Keychain.swift`.
pub const MACOS_PROVIDER_KEYCHAIN_SERVICES: &[LegacyKeychainEntrySpec] = &[
    provider("near", "sh.regents.cloak.near"),
    provider("venice", "sh.regents.cloak.venice"),
    provider("surplus", "sh.regents.cloak.surplus"),
    kc(
        "prime",
        "sh.regents.cloak.prime",
        "prime_inference",
        "Cloud Provider",
        false,
    ),
    provider("openrouter", "sh.regents.cloak.openrouter"),
    provider("engy", "sh.regents.cloak.engy"),
    provider("deepinfra", "sh.regents.cloak.deepinfra"),
    provider("akashml", "sh.regents.cloak.akashml"),
    provider("malibu", "sh.regents.cloak.malibu"),
    provider("malibu_invite", "sh.regents.cloak.malibu.invite"),
    provider("phala", "sh.regents.cloak.phala"),
    provider("chutes", "sh.regents.cloak.chutes"),
    provider("pearl", "sh.regents.cloak.pearl"),
    kc(
        "marimohub",
        "sh.regents.cloak.marimohub",
        "marimohub",
        "Notebook Hub",
        false,
    ),
];

/// macOS custody & vault Keychain services matching real Swift Keychain namespaces.
///
/// Account conventions:
/// - `""`: service-only lookup (EVM wallets store the `0x...` address as `kSecAttrAccount`).
/// - `"@profile_b64"`: `base64(SHA256(support_dir))` (`ShieldedWalletVault.swift`).
/// - `"@seed_b64"` / `"@dbkey_b64"`: `"seed.<b64>"` / `"dbkey.<b64>"` (`ZcashWalletVault` / `AztecWalletVault`).
pub const MACOS_VAULT_KEYCHAIN_SERVICES: &[LegacyKeychainEntrySpec] = &[
    kc(
        "shielded_evm",
        "sh.regents.cloak.shielded-wallet",
        "@profile_b64",
        "Private Funds · EVM (SE)",
        true,
    ),
    kc(
        "zcash_mainnet",
        "sh.regents.cloak.zcash-wallet.mainnet",
        "@seed_b64",
        "Private Funds · Zcash Mainnet",
        true,
    ),
    kc(
        "zcash_testnet",
        "sh.regents.cloak.zcash-wallet.testnet",
        "@seed_b64",
        "Private Funds · Zcash Testnet",
        true,
    ),
    kc(
        "regents_account",
        "sh.regents.cloak.regents-account",
        "regents-account-session-v1",
        "Regents Account",
        false,
    ),
    kc(
        "payment_disk",
        "sh.regents.cloak.paydisk",
        "payment disk",
        "Sealed Payment Disk",
        true,
    ),
    operating_wallet("remote_wallet", "sh.regents.cloak.wallet"),
    operating_wallet("venice_wallet", "sh.regents.cloak.venice-wallet"),
    operating_wallet("surplus_wallet", "sh.regents.cloak.surplus-wallet"),
    operating_wallet("arc_wallet", "sh.regents.cloak.arc-wallet"),
    operating_wallet("taskmarket_wallet", "sh.regents.cloak.taskmarket-wallet"),
    operating_wallet(
        "opengradient_wallet",
        "sh.regents.cloak.opengradient-wallet",
    ),
    operating_wallet("arkhai_wallet", "sh.regents.cloak.arkhai-wallet"),
    kc(
        "seal_wallet",
        "sh.regents.cloak.seal-sepolia-wallet",
        "",
        "Private Funds · SEAL Sepolia",
        true,
    ),
    kc(
        "aztec_testnet",
        "sh.regents.cloak.aztec-wallet.testnet",
        "@dbkey_b64",
        "Private Funds · Aztec Testnet",
        true,
    ),
    kc(
        "aztec_mainnet",
        "sh.regents.cloak.aztec-wallet.mainnet",
        "@dbkey_b64",
        "Private Funds · Aztec Mainnet",
        true,
    ),
    kc(
        "zama_sepolia",
        "sh.regents.cloak.zama-wallet.sepolia",
        "zama-relayer-api-key",
        "Private Funds · Zama Sepolia",
        true,
    ),
    kc(
        "zama_mainnet",
        "sh.regents.cloak.zama-wallet.ethereumMainnet",
        "zama-relayer-api-key",
        "Private Funds · Zama Mainnet",
        true,
    ),
];

pub const WIN_LINUX_LEGACY_FILES: &[(&str, &str, bool)] = &[
    (
        "chat-history.sqlite3",
        "Encrypted chat history SQLite",
        false,
    ),
    ("config.json", "Cloak settings & firewall snapshot", false),
    (
        "credentials.enc",
        "Encrypted provider credentials & wallets",
        true,
    ),
    (
        "spend-ledger.json",
        "Durable micro-USD spend ledger (non-rollback)",
        true,
    ),
    ("ai-profile.json", "Local AI Profile & memory", false),
    ("models", "Local GGUF weights (reused in place)", false),
    ("offline-data", "Offline packs (reused in place)", false),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LegacySourcePlatform {
    MacOs,
    Windows,
    Linux,
}

impl LegacySourcePlatform {
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            Self::Linux
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::MacOs => "macOS (Swift 0.11.x)",
            Self::Windows => "Windows (Tauri 0.11.x)",
            Self::Linux => "Linux (Tauri 0.11.x)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeyAvailability {
    PresentReadable,
    AbsentEmptyStore,
    MissingWithSealedData,
    LockedOrUnreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MigrationUnitAction {
    MigrateCopy,
    ReuseInPlace,
    PreserveReferenceOnly,
    HaltUnreadable,
    SkipAbsent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationArtifactItem {
    pub id: String,
    pub rel_path: Option<String>,
    pub source_sha256: Option<String>,
    pub label: String,
    pub category: String,
    pub action: MigrationUnitAction,
    pub record_count: usize,
    pub unreadable_count: usize,
    pub bytes: u64,
    pub non_rollback_ledger: bool,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationInventory {
    pub schema_version: u32,
    pub platform: LegacySourcePlatform,
    pub source_exists: bool,
    pub source_digest: String,
    pub dev_namespace: bool,
    pub key_availability: KeyAvailability,
    pub sealed_conversation_count: usize,
    pub unreadable_record_count: usize,
    pub provider_key_count: usize,
    pub vault_reference_count: usize,
    pub estimated_copy_bytes: u64,
    pub reused_in_place_bytes: u64,
    pub safe_to_proceed: bool,
    pub blocking_reason: Option<String>,
    pub items: Vec<MigrationArtifactItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MigrationPhase {
    Idle,
    LockAcquired,
    Inventoried,
    SnapshotProtected,
    Migrating,
    Verifying,
    PointerSwitched,
    RolledBack,
    FailedPreservingSource,
}

impl MigrationPhase {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::LockAcquired => "Lock acquired",
            Self::Inventoried => "Inventoried (read-only)",
            Self::SnapshotProtected => "Snapshot protected",
            Self::Migrating => "Migrating",
            Self::Verifying => "Verifying SHA-256",
            Self::PointerSwitched => "Verified & switched",
            Self::RolledBack => "Rolled back",
            Self::FailedPreservingSource => "Halted (source preserved)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationCheckpoint {
    pub schema_version: u32,
    pub run_id: String,
    pub phase: MigrationPhase,
    pub generation: u64,
    pub source_dir: String,
    pub source_digest: String,
    pub completed_unit_ids: Vec<String>,
    pub completed_digests: BTreeMap<String, String>,
    pub preserved_unreadable_ids: Vec<String>,
    pub non_rollback_ledgers: Vec<String>,
    pub snapshot_dir: String,
    pub active_pointer_switched: bool,
    pub updated_at_unix: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationExecutionConfig {
    pub source_dir: PathBuf,
    pub target_dir: PathBuf,
    pub platform: LegacySourcePlatform,
    pub dev_namespace: bool,
    pub allow_resume: bool,
    pub dry_run_only: bool,
}

/// A plain config can only preview. The caller holds other writers paused for
/// the approved run and supplies live session and pause checks through publication.
pub enum MigrationRequest<'a> {
    Preview(&'a MigrationExecutionConfig),
    Approved {
        config: &'a MigrationExecutionConfig,
        reviewed_digest: &'a str,
        session_unlocked: &'a dyn Fn() -> bool,
        writers_paused: &'a dyn Fn() -> bool,
    },
}

impl<'a> From<&'a MigrationExecutionConfig> for MigrationRequest<'a> {
    fn from(config: &'a MigrationExecutionConfig) -> Self {
        Self::Preview(config)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationRunReport {
    pub phase: MigrationPhase,
    pub inventory: MigrationInventory,
    pub checkpoint: Option<MigrationCheckpoint>,
    pub verified_record_count: usize,
    pub preserved_unreadable_count: usize,
    pub source_preserved_untouched: bool,
    pub rollback_available: bool,
    pub summary: String,
}

/// Exclusive OS-released advisory lock (`File::try_lock`) so a crash or SIGKILL never
/// strands a stale `migration.lock` file and permanently bricks resume or rollback.
struct MigrationLockGuard {
    file: File,
}

impl MigrationLockGuard {
    fn acquire(dir: &Path) -> Result<Self, PlatformError> {
        fs::create_dir_all(dir)
            .map_err(|e| PlatformError::Storage(format!("create migration dir: {e}")))?;
        let path = dir.join("migration.lock");
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| PlatformError::Storage(format!("open migration lock: {e}")))?;
        if file.try_lock().is_err() {
            return Err(storage_error(
                "another active migration writer already holds migration.lock",
            ));
        }
        let _ = file.set_len(0);
        let _ = file.seek(SeekFrom::Start(0));
        let _ = writeln!(
            file,
            "pid={}\ncreated_at={}",
            std::process::id(),
            now_unix_secs()
        );
        let _ = file.sync_all();
        Ok(Self { file })
    }
}

impl Drop for MigrationLockGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn inventory_item(
    id: impl Into<String>,
    label: impl Into<String>,
    category: &str,
    action: MigrationUnitAction,
    note: impl Into<String>,
) -> MigrationArtifactItem {
    MigrationArtifactItem {
        id: id.into(),
        label: label.into(),
        category: category.into(),
        action,
        record_count: usize::from(action != MigrationUnitAction::SkipAbsent),
        unreadable_count: usize::from(action == MigrationUnitAction::HaltUnreadable),
        rel_path: None,
        source_sha256: None,
        bytes: 0,
        non_rollback_ledger: false,
        note: note.into(),
    }
}

pub struct LegacyMigrator;

impl LegacyMigrator {
    /// Strictly read-only dry-run inventory (zero writes to source, zero key generation).
    pub fn dry_run_inventory(
        source_dir: &Path,
        platform: LegacySourcePlatform,
        dev_namespace: bool,
        vault: &dyn SecretVault,
    ) -> MigrationInventory {
        use MigrationUnitAction::*;

        let mut items = Vec::new();
        let (mut convs, mut prov_keys, mut vault_refs) = (0, 0, 0);
        let (mut copy_bytes, mut reuse_bytes) = (0u64, 0u64);
        let mut key_availability;
        let mut blocking_reason = None;
        let profile_b64 = macos_profile_hash_b64(source_dir);

        match platform {
            LegacySourcePlatform::MacOs => {
                // Real macOS uses lowercase `conversations/` (`Manifest.swift:205`); fall back to
                // `Conversations/` only when lowercase is absent (avoids double-counting on APFS).
                let (conv_rel_dir, conv_files) = scan_conversations(source_dir);
                convs = conv_files.len();
                key_availability = probe_key_readonly(
                    vault,
                    MACOS_CONVERSATION_KEYCHAIN.service,
                    MACOS_CONVERSATION_KEYCHAIN.account,
                    convs > 0,
                );
                let conv_action = match key_availability {
                    KeyAvailability::PresentReadable => MigrateCopy,
                    KeyAvailability::AbsentEmptyStore => SkipAbsent,
                    KeyAvailability::MissingWithSealedData
                    | KeyAvailability::LockedOrUnreadable => {
                        blocking_reason = Some(
                            concat!(
                                "Sealed conversations exist while Keychain key is locked or missing; ",
                                "source preserved without generating a new key."
                            )
                            .into(),
                        );
                        HaltUnreadable
                    }
                };
                if conv_files.is_empty() {
                    items.push(inventory_item(
                        "macos.conversations",
                        "Sealed .conversation files",
                        "Chat History",
                        SkipAbsent,
                        "ChaCha20-Poly1305 files authenticated by UUID.",
                    ));
                } else {
                    for file in conv_files {
                        if conv_action == MigrateCopy {
                            copy_bytes = copy_bytes.saturating_add(file.bytes);
                        }
                        items.push(MigrationArtifactItem {
                            rel_path: Some(format!("{conv_rel_dir}/{}", file.name)),
                            source_sha256: file.sha256,
                            bytes: file.bytes,
                            ..inventory_item(
                                format!("macos.conv.{}", file.name),
                                format!("Sealed conversation: {}", file.name),
                                "Chat History",
                                conv_action,
                                "ChaCha20-Poly1305 file authenticated by UUID.",
                            )
                        });
                    }
                }

                for (is_vault, specs) in [
                    (false, MACOS_PROVIDER_KEYCHAIN_SERVICES),
                    (true, MACOS_VAULT_KEYCHAIN_SERVICES),
                ] {
                    let namespace = if is_vault { "vault" } else { "keychain" };
                    for spec in specs {
                        let acct = resolve_macos_account(spec.account, &profile_b64);
                        let probe = vault.has_secret_non_interactive(spec.service, &acct);
                        let action;
                        let (label, category, note) = match probe {
                            Ok(false) => continue,
                            Ok(true) => {
                                action = PreserveReferenceOnly;
                                let note = format!(
                                    "Preserved in OS Keychain ('{}') without exporting secrets.",
                                    spec.service
                                );
                                if is_vault {
                                    vault_refs += 1;
                                    (spec.category.to_owned(), "Custody & Vaults", note)
                                } else {
                                    prov_keys += 1;
                                    (format!("Provider key: {}", spec.id), spec.category, note)
                                }
                            }
                            Err(err) => {
                                key_availability = KeyAvailability::LockedOrUnreadable;
                                action = HaltUnreadable;
                                let (kind, reason, note) = match err {
                                    PlatformError::StoreLocked(_)
                                    | PlatformError::AuthDenied(_) => (
                                        "Locked",
                                        "macOS Keychain is locked or denied; \
                                         unlock before migrating keys or vaults."
                                            .into(),
                                        "Keychain locked or denied; untouched.".into(),
                                    ),
                                    _ => (
                                        "Unreadable",
                                        format!(
                                            "macOS Keychain probe failed for '{}': {err}",
                                            spec.id
                                        ),
                                        format!("Keychain probe failed ({err}); untouched."),
                                    ),
                                };
                                blocking_reason.get_or_insert(reason);
                                (format!("{kind} Keychain: {}", spec.id), spec.category, note)
                            }
                        };
                        items.push(MigrationArtifactItem {
                            non_rollback_ledger: spec.sensitive_wallet,
                            ..inventory_item(
                                format!("macos.{namespace}.{}", spec.id),
                                label,
                                category,
                                action,
                                note,
                            )
                        });
                    }
                }

                let fixture_plist = source_dir.join("sh.regents.cloak.plist");
                let plist_opt = if is_regular_non_symlink(&fixture_plist) {
                    Some(fixture_plist)
                } else if cfg!(target_os = "macos") {
                    macos_user_defaults_plist_path().filter(|p| is_regular_non_symlink(p))
                } else {
                    None
                };
                if let Some(plist) = plist_opt {
                    let b = file_len(&plist);
                    copy_bytes = copy_bytes.saturating_add(b);
                    items.push(MigrationArtifactItem {
                        rel_path: Some("sh.regents.cloak.plist".into()),
                        source_sha256: sha256_file(&plist).ok(),
                        bytes: b,
                        ..inventory_item(
                            "macos.user_defaults",
                            "UserDefaults preferences",
                            "Settings",
                            MigrateCopy,
                            "Lists the preferences file for copying without applying its settings.",
                        )
                    });
                }
                let models_dir = if source_dir.join("models").is_dir() {
                    source_dir.join("models")
                } else {
                    source_dir.join("Models")
                };
                let mb = dir_bytes(&models_dir);
                if mb > 0 {
                    reuse_bytes = reuse_bytes.saturating_add(mb);
                    items.push(MigrationArtifactItem {
                        bytes: mb,
                        ..inventory_item(
                            "macos.models",
                            "Local model weights",
                            "Local Models",
                            ReuseInPlace,
                            "Reused in place with zero duplication.",
                        )
                    });
                }
            }
            LegacySourcePlatform::Windows | LegacySourcePlatform::Linux => {
                let has_db = source_dir.join("chat-history.sqlite3").is_file();
                let has_creds = source_dir.join("credentials.enc").is_file();
                key_availability = probe_key_readonly(
                    vault,
                    "sh.regents.cloak.master",
                    "chat_history",
                    has_db || has_creds,
                );
                let key_blocked = matches!(
                    key_availability,
                    KeyAvailability::LockedOrUnreadable | KeyAvailability::MissingWithSealedData
                );
                // A standalone copy of the main file can omit committed chats.
                // Leave journaled stores together for the service's SQLite backup.
                let journals: Vec<_> = ["chat-history.sqlite3-wal", "chat-history.sqlite3-journal"]
                    .into_iter()
                    .filter(|name| !matches!(source_dir.join(name).try_exists(), Ok(false)))
                    .collect();
                if !journals.is_empty() && !has_db {
                    blocking_reason =
                        Some("Restore the original chat database alongside its journal.".into());
                }
                for &(rel, desc, sensitive) in WIN_LINUX_LEGACY_FILES {
                    let full = source_dir.join(rel);
                    let exists = full.exists();
                    let is_weights = matches!(rel, "models" | "offline-data");
                    let journaled = rel == "chat-history.sqlite3" && !journals.is_empty();
                    let bytes = if full.is_dir() {
                        dir_bytes(&full)
                    } else {
                        file_len(&full)
                    };
                    let mut action = if !exists {
                        SkipAbsent
                    } else if is_weights {
                        reuse_bytes = reuse_bytes.saturating_add(bytes);
                        ReuseInPlace
                    } else if sensitive {
                        vault_refs += 1;
                        PreserveReferenceOnly
                    } else if journaled {
                        PreserveReferenceOnly
                    } else {
                        copy_bytes = copy_bytes.saturating_add(bytes);
                        MigrateCopy
                    };
                    if matches!(rel, "chat-history.sqlite3" | "credentials.enc") && exists {
                        if rel == "chat-history.sqlite3" {
                            convs = 1;
                        }
                        if key_blocked {
                            action = HaltUnreadable;
                            if blocking_reason.is_none() {
                                blocking_reason = Some(format!(
                                    "Encrypted {rel} found while OS secret store is locked or missing; source preserved."
                                ));
                            }
                        }
                    }
                    let src_hash = if exists && !is_weights {
                        let logs = if journaled { journals.as_slice() } else { &[] };
                        source_file_digest(&full, logs)
                    } else {
                        None
                    };
                    let note = if journaled {
                        "Kept with its journal for the chat history import."
                    } else {
                        desc
                    };
                    items.push(MigrationArtifactItem {
                        rel_path: (exists && !full.is_dir()).then(|| rel.into()),
                        source_sha256: src_hash,
                        bytes,
                        non_rollback_ledger: sensitive,
                        ..inventory_item(format!("winlinux.{rel}"), rel, desc, action, note)
                    });
                }
            }
        }

        if blocking_reason.is_none()
            && (key_availability == KeyAvailability::LockedOrUnreadable
                || items.iter().any(|item| {
                    (item.action == MigrateCopy
                        || (item.action == PreserveReferenceOnly && item.rel_path.is_some()))
                        && item.source_sha256.is_none()
                }))
        {
            blocking_reason =
                Some("Unlock the original store and check file access before migrating.".into());
        }
        let source_digest = compute_inventory_digest(source_dir, platform, dev_namespace, &items);
        MigrationInventory {
            schema_version: MIGRATION_SCHEMA_VERSION,
            platform,
            source_exists: source_dir.is_dir(),
            source_digest,
            dev_namespace,
            key_availability,
            sealed_conversation_count: convs,
            unreadable_record_count: items.iter().map(|item| item.unreadable_count).sum(),
            provider_key_count: prov_keys,
            vault_reference_count: vault_refs,
            estimated_copy_bytes: copy_bytes,
            reused_in_place_bytes: reuse_bytes,
            safe_to_proceed: blocking_reason.is_none(),
            blocking_reason,
            items,
        }
    }

    pub fn execute_transactional<'a>(
        request: impl Into<MigrationRequest<'a>>,
        vault: &dyn SecretVault,
    ) -> Result<MigrationRunReport, PlatformError> {
        let request = request.into();
        let cfg = match &request {
            MigrationRequest::Preview(cfg) | MigrationRequest::Approved { config: cfg, .. } => *cfg,
        };
        let scan =
            || Self::dry_run_inventory(&cfg.source_dir, cfg.platform, cfg.dev_namespace, vault);
        let inventory = scan();
        if cfg.dry_run_only || !inventory.source_exists || !inventory.safe_to_proceed {
            let (phase, summary) = if cfg.dry_run_only {
                (
                    MigrationPhase::Inventoried,
                    "Read-only inventory complete. No files were written.".into(),
                )
            } else {
                (
                    MigrationPhase::FailedPreservingSource,
                    inventory
                        .blocking_reason
                        .clone()
                        .unwrap_or_else(|| "Legacy source directory does not exist.".into()),
                )
            };
            return Ok(MigrationRunReport {
                phase,
                verified_record_count: 0,
                preserved_unreadable_count: inventory.unreadable_record_count,
                source_preserved_untouched: true,
                rollback_available: false,
                summary,
                inventory,
                checkpoint: None,
            });
        }
        let MigrationRequest::Approved {
            reviewed_digest,
            session_unlocked,
            writers_paused,
            ..
        } = request
        else {
            return Err(PlatformError::AuthDenied(
                "Review and approve the migration first.".into(),
            ));
        };
        let check_session = || {
            if !session_unlocked() {
                return Err(PlatformError::AuthDenied(
                    "Unlock Cloak before migrating.".into(),
                ));
            }
            if !writers_paused() {
                return Err(storage_error("Pause other writers before migrating."));
            }
            Ok(())
        };
        check_session()?;
        if reviewed_digest != inventory.source_digest {
            return Err(inventory_changed());
        }
        let original_key = readable_key_digest(&inventory, vault)?;
        let target_root = migration_root(&cfg.target_dir, cfg.dev_namespace);
        if paths_overlap(&cfg.source_dir, &target_root) {
            return Err(PlatformError::InvalidInput(
                "migration target directory must be disjoint from source directory".into(),
            ));
        }
        let recheck = || {
            check_session()?;
            let current = scan();
            if !current.source_exists
                || !current.safe_to_proceed
                || current.source_digest != reviewed_digest
                || readable_key_digest(&current, vault)? != original_key
            {
                return Err(inventory_changed());
            }
            check_session()
        };

        check_session()?;
        let _lock = MigrationLockGuard::acquire(&target_root)?;
        recheck()?;
        let cp_path = target_root.join("migration-checkpoint.kv");
        let ptr_path = target_root.join("active-store-pointer.kv");
        let active = read_pointer(&ptr_path)?;
        let source_canon = canonical_path_string(&cfg.source_dir);
        let profile =
            compute_inventory_digest(&cfg.source_dir, cfg.platform, cfg.dev_namespace, &[]);
        let previous =
            if cp_path.try_exists().map_err(migration_io)? {
                Some(read_checkpoint(&cp_path).ok_or_else(|| {
                    storage_error("Cannot read the existing migration checkpoint.")
                })?)
            } else {
                None
            };
        if let Some(body) = active.as_deref() {
            let generation = pointer_generation(body, &profile)?;
            let cp = previous
                .as_ref()
                .filter(|cp| cp.generation >= generation)
                .ok_or_else(|| {
                    storage_error("The active generation has no matching checkpoint.")
                })?;
            // The pointer is the commit record. A crash can leave the checkpoint at Verifying.
            if cp.generation == generation {
                if body != pointer_body(cp, &profile) {
                    return Err(storage_error("The active pointer and checkpoint disagree."));
                }
                if !cp.active_pointer_switched {
                    verify_generation(&target_root, body, &profile)?;
                    return finish_migration(&cp_path, cp.clone(), inventory);
                }
            }
        }

        let resume = cfg.allow_resume
            && previous.as_ref().is_some_and(|cp| {
                !cp.active_pointer_switched && cp.phase != MigrationPhase::RolledBack
            });
        let mut cp = if resume {
            let cp = previous.expect("resuming a checkpoint");
            if cp.source_dir != source_canon || cp.source_digest != reviewed_digest {
                return Err(inventory_changed());
            }
            cp
        } else {
            let next_gen = previous
                .as_ref()
                .map_or(0, |cp| cp.generation)
                .checked_add(1)
                .ok_or_else(|| storage_error("No migration generations remain."))?;
            let snapshot = target_root.join(format!("rollback-snapshot-gen-{next_gen}"));
            let staged = target_root.join(format!("staged-gen-{next_gen}"));
            if snapshot.try_exists().map_err(migration_io)?
                || staged.try_exists().map_err(migration_io)?
            {
                return Err(storage_error("The next generation already exists."));
            }
            let mut cp = new_checkpoint(&snapshot, &source_canon, reviewed_digest, next_gen);
            cp.non_rollback_ledgers = inventory
                .items
                .iter()
                .filter(|item| {
                    item.non_rollback_ledger && item.action != MigrationUnitAction::SkipAbsent
                })
                .map(|item| item.id.clone())
                .collect();
            // Reserve the generation before creating either directory.
            write_checkpoint_atomic(&cp_path, &cp)?;
            cp
        };
        let snapshot_dir = target_root.join(format!("rollback-snapshot-gen-{}", cp.generation));
        let staged_dir = target_root.join(format!("staged-gen-{}", cp.generation));
        let prior = snapshot_dir.join("previous-active-store-pointer.kv");
        if cp.phase == MigrationPhase::LockAcquired {
            fs::create_dir_all(&snapshot_dir).map_err(migration_io)?;
            fs::create_dir_all(&staged_dir).map_err(migration_io)?;
        }
        if !is_real_dir(&snapshot_dir) || !is_real_dir(&staged_dir) {
            return Err(storage_error("Cannot open the migration generation."));
        }
        let prior_body = active.as_deref().unwrap_or(NO_PREVIOUS_POINTER);
        if cp.phase == MigrationPhase::LockAcquired {
            // Missing or truncated backups must never mean first publication.
            write_text_atomic(&prior, prior_body)?;
            write_text_atomic(
                &snapshot_dir.join("inventory-snapshot.kv"),
                &format_inventory_snapshot(&inventory),
            )?;
            cp.phase = MigrationPhase::SnapshotProtected;
            write_checkpoint_atomic(&cp_path, &cp)?;
        } else if fs::read_to_string(&prior).map_err(migration_io)? != prior_body {
            return Err(storage_error(
                "The previous generation changed. Migration stopped.",
            ));
        }

        cp.phase = MigrationPhase::Migrating;
        write_checkpoint_atomic(&cp_path, &cp)?;
        let stop = |mut cp: MigrationCheckpoint, inventory, verified, reason: &str| {
            cp.phase = MigrationPhase::FailedPreservingSource;
            cp.updated_at_unix = now_unix_secs();
            let summary = format!("{reason} Migration stopped without switching stores.");
            checkpoint_report(&cp_path, cp, inventory, verified, summary)
        };
        let mut verified = 0;
        for item in &inventory.items {
            if cp.completed_unit_ids.contains(&item.id) {
                if !is_resumed_unit_intact(item, &staged_dir, &cp) {
                    return stop(
                        cp,
                        inventory,
                        verified,
                        "A previously verified file changed.",
                    );
                }
                verified += item.record_count;
                continue;
            }
            check_session()?;
            match item.action {
                MigrationUnitAction::MigrateCopy => {
                    let (Some(rel), Some(expected)) = (&item.rel_path, &item.source_sha256) else {
                        return Err(storage_error("A migration file could not be verified."));
                    };
                    let mut src = cfg.source_dir.join(rel);
                    if item.id == "macos.user_defaults" && !is_regular_non_symlink(&src) {
                        src = macos_user_defaults_plist_path().ok_or_else(inventory_changed)?;
                    }
                    if sha256_file(&src)? != *expected || file_len(&src) != item.bytes {
                        return stop(cp, inventory, verified, "A source file changed.");
                    }
                    let dst = staged_dir.join(rel);
                    copy_file_atomic(&src, &dst, &target_root)?;
                    if sha256_file(&dst)? != *expected
                        || sha256_file(&src)? != *expected
                        || file_len(&dst) != item.bytes
                    {
                        return stop(cp, inventory, verified, "The staged copy changed.");
                    }
                    cp.completed_digests
                        .insert(item.id.clone(), expected.clone());
                }
                MigrationUnitAction::ReuseInPlace | MigrationUnitAction::PreserveReferenceOnly => {}
                MigrationUnitAction::HaltUnreadable => {
                    cp.preserved_unreadable_ids.push(item.id.clone());
                    return stop(
                        cp,
                        inventory,
                        verified,
                        "An original item could not be read.",
                    );
                }
                MigrationUnitAction::SkipAbsent => continue,
            }
            verified += item.record_count;
            cp.completed_unit_ids.push(item.id.clone());
            cp.updated_at_unix = now_unix_secs();
            write_checkpoint_atomic(&cp_path, &cp)?;
        }

        cp.phase = MigrationPhase::Verifying;
        cp.updated_at_unix = now_unix_secs();
        write_checkpoint_atomic(&cp_path, &cp)?;
        let body = pointer_body(&cp, &profile);
        verify_generation(&target_root, &body, &profile)?;
        recheck()?;
        if read_pointer(&ptr_path)? != active {
            return stop(cp, inventory, verified, "The active store changed.");
        }
        if let Some(previous) = active {
            write_text_atomic(&target_root.join("active-store-pointer.kv.prev"), &previous)?;
        }
        check_session()?;
        publish_pointer(&ptr_path, &body)?;
        finish_migration(&cp_path, cp, inventory)
    }

    /// Only the verified content pointer moves. Keep the hold on spending,
    /// approvals and key changes until the caller reconciles their live stores.
    /// No migration or rollback copies or restores those stores or releases the hold.
    pub fn rollback_active_pointer(
        target_dir: &Path,
    ) -> Result<MigrationCheckpoint, PlatformError> {
        Self::rollback_active_pointer_in(target_dir, false)
    }

    pub fn rollback_active_pointer_in(
        target_dir: &Path,
        dev_namespace: bool,
    ) -> Result<MigrationCheckpoint, PlatformError> {
        let target_root = migration_root(target_dir, dev_namespace);
        let _lock = MigrationLockGuard::acquire(&target_root)?;
        let cp_path = target_root.join("migration-checkpoint.kv");
        let mut cp = read_checkpoint(&cp_path)
            .ok_or_else(|| storage_error("no migration checkpoint found"))?;
        if cp.phase == MigrationPhase::RolledBack {
            return Err(storage_error("Migration was already rolled back."));
        }
        let path = target_root.join("active-store-pointer.kv");
        let active = read_pointer(&path)?;
        let snapshot = target_root.join(format!("rollback-snapshot-gen-{}", cp.generation));
        let previous = fs::read_to_string(snapshot.join("previous-active-store-pointer.kv"))
            .map_err(migration_io)?;
        // A retry after a committed rollback only needs the final checkpoint.
        let restored = (previous != NO_PREVIOUS_POINTER).then_some(previous.as_str());
        if !cp.active_pointer_switched || active.as_deref() != restored {
            let current = active
                .as_deref()
                .ok_or_else(|| storage_error("No active generation."))?;
            let profile = pointer_field(current, "profile")?;
            if current != pointer_body(&cp, profile) {
                return Err(storage_error(
                    "This migration did not switch the active store.",
                ));
            }
            if !cp.active_pointer_switched {
                cp.active_pointer_switched = true;
                cp.phase = MigrationPhase::PointerSwitched;
                write_checkpoint_atomic(&cp_path, &cp)?;
            }
            if restored.is_none() {
                if target_root
                    .join("active-store-pointer.kv.prev")
                    .try_exists()
                    .map_err(migration_io)?
                {
                    return Err(storage_error("The previous store pointer is inconsistent."));
                }
                fs::remove_file(&path).map_err(migration_io)?;
                sync_parent_dir(&path)?;
            } else {
                if pointer_generation(&previous, profile)? >= cp.generation
                    || read_pointer(&target_root.join("active-store-pointer.kv.prev"))?.as_deref()
                        != Some(previous.as_str())
                {
                    return Err(storage_error(
                        "The rollback snapshot does not match the previous store.",
                    ));
                }
                verify_generation(&target_root, &previous, profile)?;
                publish_pointer(&path, &previous)?;
            }
        }
        cp.phase = MigrationPhase::RolledBack;
        cp.active_pointer_switched = false;
        cp.updated_at_unix = now_unix_secs();
        write_checkpoint_atomic(&cp_path, &cp)?;
        Ok(cp)
    }
}

fn migration_root(target_dir: &Path, dev_namespace: bool) -> PathBuf {
    if dev_namespace {
        target_dir.join("dev-migration-trial")
    } else {
        target_dir.to_owned()
    }
}

fn storage_error(message: &str) -> PlatformError {
    PlatformError::Storage(message.into())
}

fn migration_io(error: std::io::Error) -> PlatformError {
    PlatformError::Storage(format!("Migration storage: {error}"))
}

fn inventory_changed() -> PlatformError {
    storage_error("The original store changed. Review it again before migrating.")
}

// Metadata-only presence checks are sufficient for references that stay in the
// Keychain. For sealed data, require a real read and compare only in memory.
fn readable_key_digest(
    inventory: &MigrationInventory,
    vault: &dyn SecretVault,
) -> Result<Option<[u8; 32]>, PlatformError> {
    let (service, account) = match inventory.platform {
        LegacySourcePlatform::MacOs if inventory.sealed_conversation_count > 0 => (
            MACOS_CONVERSATION_KEYCHAIN.service,
            MACOS_CONVERSATION_KEYCHAIN.account,
        ),
        LegacySourcePlatform::Windows | LegacySourcePlatform::Linux
            if inventory.sealed_conversation_count > 0
                || inventory.items.iter().any(|item| {
                    item.id == "winlinux.credentials.enc"
                        && item.action != MigrationUnitAction::SkipAbsent
                }) =>
        {
            ("sh.regents.cloak.master", "chat_history")
        }
        _ => return Ok(None),
    };
    let key = vault
        .get_secret(service, account)?
        .filter(|key| !key.is_empty())
        .ok_or_else(|| PlatformError::StoreLocked("Unlock or restore the original key.".into()))?;
    Ok(Some(sha256_bytes(key.as_bytes())))
}

fn finish_migration(
    path: &Path,
    mut cp: MigrationCheckpoint,
    inventory: MigrationInventory,
) -> Result<MigrationRunReport, PlatformError> {
    cp.phase = MigrationPhase::PointerSwitched;
    cp.active_pointer_switched = true;
    let verified = cp.completed_unit_ids.len();
    let summary = format!(
        "Verified and switched to generation {}. The original store is unchanged.",
        cp.generation
    );
    checkpoint_report(path, cp, inventory, verified, summary)
}

fn checkpoint_report(
    path: &Path,
    cp: MigrationCheckpoint,
    inventory: MigrationInventory,
    verified_record_count: usize,
    summary: String,
) -> Result<MigrationRunReport, PlatformError> {
    write_checkpoint_atomic(path, &cp)?;
    Ok(MigrationRunReport {
        phase: cp.phase,
        verified_record_count,
        preserved_unreadable_count: cp.preserved_unreadable_ids.len(),
        source_preserved_untouched: true,
        rollback_available: cp.phase == MigrationPhase::PointerSwitched,
        summary,
        inventory,
        checkpoint: Some(cp),
    })
}

fn read_pointer(path: &Path) -> Result<Option<String>, PlatformError> {
    match fs::read_to_string(path) {
        Ok(body) => Ok(Some(body)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(migration_io(e)),
    }
}

fn publish_pointer(path: &Path, body: &str) -> Result<(), PlatformError> {
    // A replacement or directory sync can report an error after the switch.
    if let Err(error) = write_text_atomic(path, body)
        && read_pointer(path)?.as_deref() != Some(body)
    {
        return Err(error);
    }
    Ok(())
}

fn pointer_body(cp: &MigrationCheckpoint, profile: &str) -> String {
    format!(
        concat!(
            "schema_version={}\nrun_id={}\ngeneration={}\nstaged_dir=staged-gen-{}\n",
            "profile={}\nsource_digest={}\ncontent_digest={}\nverified_records={}\nswitched_at_unix={}\n"
        ),
        cp.schema_version,
        cp.run_id,
        cp.generation,
        cp.generation,
        profile,
        cp.source_digest,
        sha256_hex(join_digests(&cp.completed_digests).as_bytes()),
        cp.completed_unit_ids.len(),
        cp.updated_at_unix,
    )
}

fn pointer_field<'a>(body: &'a str, name: &str) -> Result<&'a str, PlatformError> {
    body.lines()
        .filter_map(|line| line.split_once('='))
        .find_map(|(key, value)| (key == name).then_some(value))
        .ok_or_else(|| storage_error("Incomplete store pointer."))
}

fn pointer_generation(body: &str, profile: &str) -> Result<u64, PlatformError> {
    let generation = pointer_field(body, "generation")?
        .parse::<u64>()
        .unwrap_or_default();
    if generation == 0
        || pointer_field(body, "schema_version")? != MIGRATION_SCHEMA_VERSION.to_string()
        || pointer_field(body, "profile")? != profile
        || pointer_field(body, "staged_dir")? != format!("staged-gen-{generation}")
    {
        return Err(storage_error("Incompatible store generation."));
    }
    Ok(generation)
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

// Only these content files can move with the pointer. Everything else, including
// cloak_core::storage::FINANCIAL_STATE_REL_PATHS, nonces and rotations, stays live.
fn verify_generation(root: &Path, body: &str, profile: &str) -> Result<(), PlatformError> {
    let generation = pointer_generation(body, profile)?;
    let stage = root.join(format!("staged-gen-{generation}"));
    let invalid = || storage_error("The staged content changed or contains incompatible files.");
    if !is_real_dir(&stage) {
        return Err(invalid());
    }
    let mut hashes = BTreeMap::new();
    for entry in fs::read_dir(&stage).map_err(migration_io)? {
        let entry = entry.map_err(migration_io)?;
        let path = entry.path();
        let name = entry.file_name().into_string().map_err(|_| invalid())?;
        match name.as_str() {
            "conversations" | "Conversations" if is_real_dir(&path) => {
                for file in fs::read_dir(path).map_err(migration_io)? {
                    let file = file.map_err(migration_io)?;
                    let name = file.file_name().into_string().map_err(|_| invalid())?;
                    if !name.ends_with(".conversation")
                        || hashes
                            .insert(format!("macos.conv.{name}"), sha256_file(&file.path())?)
                            .is_some()
                    {
                        return Err(invalid());
                    }
                }
            }
            "sh.regents.cloak.plist" => {
                hashes.insert("macos.user_defaults".into(), sha256_file(&path)?);
            }
            "chat-history.sqlite3" | "config.json" | "ai-profile.json" => {
                hashes.insert(format!("winlinux.{name}"), sha256_file(&path)?);
            }
            _ => return Err(invalid()),
        }
    }
    if pointer_field(body, "content_digest")? != sha256_hex(join_digests(&hashes).as_bytes()) {
        return Err(invalid());
    }
    Ok(())
}

fn is_resumed_unit_intact(
    item: &MigrationArtifactItem,
    staged_dir: &Path,
    cp: &MigrationCheckpoint,
) -> bool {
    if item.action != MigrationUnitAction::MigrateCopy {
        return true;
    }
    let (Some(rel), Some(expected_sha)) = (&item.rel_path, &item.source_sha256) else {
        return false;
    };
    if cp.completed_digests.get(&item.id) != Some(expected_sha) {
        return false;
    }
    let dst = staged_dir.join(rel);
    dst.is_file()
        && file_len(&dst) == item.bytes
        && sha256_file(&dst).ok().as_ref() == Some(expected_sha)
}

fn macos_profile_hash_b64(source_dir: &Path) -> String {
    let canon = canonical_path_string(source_dir);
    base64_encode(&sha256_bytes(canon.as_bytes()))
}

fn resolve_macos_account(template: &str, profile_b64: &str) -> String {
    match template {
        "@profile_b64" => profile_b64.to_owned(),
        "@seed_b64" => format!("seed.{profile_b64}"),
        "@dbkey_b64" => format!("dbkey.{profile_b64}"),
        other => other.to_owned(),
    }
}

fn canonical_path_string(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn canonicalize_closest(path: &Path) -> PathBuf {
    if let Ok(c) = fs::canonicalize(path) {
        return c;
    }
    let mut tail = Vec::new();
    let mut cur = path.to_path_buf();
    while !cur.exists() {
        let Some(name) = cur.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        if !cur.pop() {
            break;
        }
    }
    let mut base = fs::canonicalize(&cur).unwrap_or(cur);
    for seg in tail.into_iter().rev() {
        base.push(seg);
    }
    base
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    let ca = canonicalize_closest(a);
    let cb = canonicalize_closest(b);
    ca == cb || cb.starts_with(&ca) || ca.starts_with(&cb)
}

fn probe_key_readonly(
    vault: &dyn SecretVault,
    service: &str,
    account: &str,
    has_sealed_data: bool,
) -> KeyAvailability {
    match vault.has_secret_non_interactive(service, account) {
        Ok(true) => KeyAvailability::PresentReadable,
        Ok(false) if has_sealed_data => KeyAvailability::MissingWithSealedData,
        Ok(false) => KeyAvailability::AbsentEmptyStore,
        Err(PlatformError::StoreLocked(_)) | Err(PlatformError::AuthDenied(_)) => {
            KeyAvailability::LockedOrUnreadable
        }
        Err(_) if has_sealed_data => KeyAvailability::LockedOrUnreadable,
        Err(_) => KeyAvailability::AbsentEmptyStore,
    }
}

struct ScannedFile {
    name: String,
    bytes: u64,
    sha256: Option<String>,
}

fn scan_conversations(source_dir: &Path) -> (&'static str, Vec<ScannedFile>) {
    let Some(rel_label) = ["conversations", "Conversations"]
        .into_iter()
        .find(|name| source_dir.join(name).is_dir())
    else {
        return ("conversations", Vec::new());
    };
    let Ok(entries) = fs::read_dir(source_dir.join(rel_label)) else {
        return (rel_label, Vec::new());
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if is_regular_non_symlink(&p)
            && p.extension().is_some_and(|ext| ext == "conversation")
            && let Some(fname) = p.file_name().and_then(|n| n.to_str())
        {
            found.push(ScannedFile {
                name: fname.to_owned(),
                bytes: file_len(&p),
                sha256: sha256_file(&p).ok(),
            });
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    (rel_label, found)
}

fn dir_bytes(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .ok()
        .map(|es| {
            es.flatten()
                .fold(0u64, |acc, e| acc.saturating_add(file_len(&e.path())))
        })
        .unwrap_or(0)
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn is_regular_non_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

fn macos_user_defaults_plist_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| {
        PathBuf::from(h)
            .join("Library")
            .join("Preferences")
            .join("sh.regents.cloak.plist")
    })
}

fn unique_part_path(dst: &Path) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let mut name = OsString::from(dst.as_os_str());
    name.push(format!(".part.{}.{n}", std::process::id()));
    PathBuf::from(name)
}

fn sync_parent_dir(path: &Path) -> Result<(), PlatformError> {
    #[cfg(unix)]
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        File::open(parent)
            .and_then(|d| d.sync_all())
            .map_err(|e| PlatformError::Storage(format!("sync parent dir: {e}")))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn source_file_digest(path: &Path, journals: &[&str]) -> Option<String> {
    let hash = sha256_file(path).ok()?;
    journals.iter().try_fold(hash, |db, name| {
        let log = sha256_file(&path.with_file_name(name)).ok()?;
        Some(sha256_hex(format!("{db}|{name}|{log}").as_bytes()))
    })
}

fn sha256_file(path: &Path) -> Result<String, PlatformError> {
    if !is_regular_non_symlink(path) {
        return Err(PlatformError::Storage(format!(
            "refusing non-regular file or symlink for SHA-256: {}",
            path.display()
        )));
    }
    let read_error = |e| PlatformError::Storage(format!("read for SHA-256: {e}"));
    let file = File::open(path).map_err(read_error)?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = crate::Sha256Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(read_error)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(crate::sha256_hex_digest(hasher.finalize()))
}

fn copy_file_atomic(src: &Path, dst: &Path, root: &Path) -> Result<(), PlatformError> {
    if !is_regular_non_symlink(src) {
        return Err(PlatformError::Storage(format!(
            "refusing to migrate symlink or non-regular file: {}",
            src.display()
        )));
    }
    // A killed copy may leave a partial file. Keep it outside the published tree.
    write_atomic(dst, &root.join("migration-copy"), |file| {
        let mut reader = BufReader::with_capacity(64 * 1024, File::open(src)?);
        std::io::copy(&mut reader, file).map(drop)
    })
}

fn compute_inventory_digest(
    source: &Path,
    platform: LegacySourcePlatform,
    dev_namespace: bool,
    items: &[MigrationArtifactItem],
) -> String {
    let mut acc = format!(
        "{platform:?}|{dev_namespace}|{}\n",
        kv_escape(&canonical_path_string(source))
    );
    for item in items {
        let _ = writeln!(
            acc,
            "{}|{}|{}|{}",
            kv_escape(&item.id),
            kv_escape(item.rel_path.as_deref().unwrap_or_default()),
            item.bytes,
            item.source_sha256.as_deref().unwrap_or_default()
        );
    }
    sha256_hex(acc.as_bytes())
}

fn new_checkpoint(
    snapshot_dir: &Path,
    source_dir: &str,
    source_digest: &str,
    generation: u64,
) -> MigrationCheckpoint {
    MigrationCheckpoint {
        schema_version: MIGRATION_SCHEMA_VERSION,
        run_id: format!("mig-{}-{generation}", now_unix_secs()),
        phase: MigrationPhase::LockAcquired,
        generation,
        source_dir: source_dir.to_owned(),
        source_digest: source_digest.to_owned(),
        completed_unit_ids: Vec::new(),
        completed_digests: BTreeMap::new(),
        preserved_unreadable_ids: Vec::new(),
        non_rollback_ledgers: Vec::new(),
        snapshot_dir: snapshot_dir.to_string_lossy().into_owned(),
        active_pointer_switched: false,
        updated_at_unix: now_unix_secs(),
    }
}

fn phase_wire(p: MigrationPhase) -> &'static str {
    match p {
        MigrationPhase::Idle => "idle",
        MigrationPhase::LockAcquired => "lock_acquired",
        MigrationPhase::Inventoried => "inventoried",
        MigrationPhase::SnapshotProtected => "snapshot_protected",
        MigrationPhase::Migrating => "migrating",
        MigrationPhase::Verifying => "verifying",
        MigrationPhase::PointerSwitched => "pointer_switched",
        MigrationPhase::RolledBack => "rolled_back",
        MigrationPhase::FailedPreservingSource => "failed_preserving_source",
    }
}

fn parse_phase(s: &str) -> MigrationPhase {
    match s {
        "idle" => MigrationPhase::Idle,
        "lock_acquired" => MigrationPhase::LockAcquired,
        "inventoried" => MigrationPhase::Inventoried,
        "snapshot_protected" => MigrationPhase::SnapshotProtected,
        "migrating" => MigrationPhase::Migrating,
        "verifying" => MigrationPhase::Verifying,
        "pointer_switched" => MigrationPhase::PointerSwitched,
        "rolled_back" => MigrationPhase::RolledBack,
        _ => MigrationPhase::FailedPreservingSource,
    }
}

fn kv_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '\n' => out.push_str("%0A"),
            '\r' => out.push_str("%0D"),
            ',' => out.push_str("%2C"),
            '=' => out.push_str("%3D"),
            '|' => out.push_str("%7C"),
            c => out.push(c),
        }
    }
    out
}

fn kv_unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((h << 4) | l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn join_escaped_csv(items: &[String]) -> String {
    items
        .iter()
        .map(|s| kv_escape(s))
        .collect::<Vec<_>>()
        .join(",")
}

fn split_escaped_csv(v: &str) -> Vec<String> {
    v.split(',')
        .filter(|s| !s.is_empty())
        .map(kv_unescape)
        .collect()
}

fn join_digests(map: &BTreeMap<String, String>) -> String {
    map.iter()
        .map(|(k, v)| format!("{}|{}", kv_escape(k), kv_escape(v)))
        .collect::<Vec<_>>()
        .join(",")
}

fn split_digests(v: &str) -> BTreeMap<String, String> {
    v.split(',')
        .filter_map(|entry| entry.split_once('|'))
        .map(|(k, val)| (kv_unescape(k), kv_unescape(val)))
        .collect()
}

fn read_checkpoint(path: &Path) -> Option<MigrationCheckpoint> {
    let raw = fs::read_to_string(path).ok()?;
    let mut cp = new_checkpoint(Path::new(""), "", "", 0);
    cp.schema_version = 0;
    cp.run_id.clear();
    for line in raw.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k {
            "schema_version" => cp.schema_version = v.parse().ok()?,
            "run_id" => cp.run_id = kv_unescape(v),
            "phase" => cp.phase = parse_phase(v),
            "generation" => cp.generation = v.parse().ok()?,
            "source_dir" => cp.source_dir = kv_unescape(v),
            "source_digest" => cp.source_digest = kv_unescape(v),
            "completed" => cp.completed_unit_ids = split_escaped_csv(v),
            "completed_digests" => cp.completed_digests = split_digests(v),
            "unreadable" => cp.preserved_unreadable_ids = split_escaped_csv(v),
            "non_rollback" => cp.non_rollback_ledgers = split_escaped_csv(v),
            "snapshot_dir" => cp.snapshot_dir = kv_unescape(v),
            "active_pointer_switched" => cp.active_pointer_switched = v == "true",
            "updated_at_unix" => cp.updated_at_unix = v.parse().ok()?,
            _ => {}
        }
    }
    (cp.schema_version == MIGRATION_SCHEMA_VERSION
        && cp.generation > 0
        && !cp.run_id.is_empty()
        && !cp.source_dir.is_empty()
        && !cp.source_digest.is_empty())
    .then_some(cp)
}

fn write_checkpoint_atomic(path: &Path, cp: &MigrationCheckpoint) -> Result<(), PlatformError> {
    let body = format!(
        concat!(
            "schema_version={}\nrun_id={}\nphase={}\ngeneration={}\n",
            "source_dir={}\nsource_digest={}\n",
            "completed={}\ncompleted_digests={}\nunreadable={}\nnon_rollback={}\n",
            "snapshot_dir={}\nactive_pointer_switched={}\nupdated_at_unix={}\n"
        ),
        cp.schema_version,
        kv_escape(&cp.run_id),
        phase_wire(cp.phase),
        cp.generation,
        kv_escape(&cp.source_dir),
        kv_escape(&cp.source_digest),
        join_escaped_csv(&cp.completed_unit_ids),
        join_digests(&cp.completed_digests),
        join_escaped_csv(&cp.preserved_unreadable_ids),
        join_escaped_csv(&cp.non_rollback_ledgers),
        kv_escape(&cp.snapshot_dir),
        cp.active_pointer_switched,
        cp.updated_at_unix,
    );
    write_text_atomic(path, &body)
}

fn format_inventory_snapshot(inv: &MigrationInventory) -> String {
    format!(
        concat!(
            "schema_version={}\nplatform={}\nsource_digest={}\nsealed_conversations={}\n",
            "unreadable_records={}\nprovider_keys={}\nvault_refs={}\n",
            "estimated_copy_bytes={}\nreused_in_place_bytes={}\nsafe_to_proceed={}\n"
        ),
        inv.schema_version,
        inv.platform.label(),
        inv.source_digest,
        inv.sealed_conversation_count,
        inv.unreadable_record_count,
        inv.provider_key_count,
        inv.vault_reference_count,
        inv.estimated_copy_bytes,
        inv.reused_in_place_bytes,
        inv.safe_to_proceed
    )
}

fn write_text_atomic(path: &Path, content: &str) -> Result<(), PlatformError> {
    write_atomic(path, path, |file| file.write_all(content.as_bytes()))
}

fn write_atomic(
    path: &Path,
    temp_base: &Path,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> Result<(), PlatformError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(migration_io)?;
        if !is_real_dir(parent) {
            return Err(storage_error("Invalid migration directory."));
        }
    }
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()) {
        return Err(storage_error("Cannot replace a symbolic link."));
    }
    let tmp = unique_part_path(temp_base);
    let mut file = File::create_new(&tmp).map_err(migration_io)?;
    let written = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = written.and_then(|()| replace_file(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(migration_io(err));
    }
    sync_parent_dir(path)
}

#[cfg(not(windows))]
fn replace_file(tmp: &Path, path: &Path) -> std::io::Result<()> {
    fs::rename(tmp, path)
}

#[cfg(windows)]
fn replace_file(tmp: &Path, path: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_WRITE_THROUGH, MoveFileExW, ReplaceFileW,
    };

    let exists = path.try_exists()?;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let source = wide(tmp);
    let target = wide(path);
    // SAFETY: Both NUL-terminated buffers live through the call. The synced
    // temp file is on the same volume. Initial publication cannot replace a racing file.
    let ok = unsafe {
        if exists {
            ReplaceFileW(target.as_ptr(), source.as_ptr(), null(), 0, null(), null())
        } else {
            MoveFileExW(source.as_ptr(), target.as_ptr(), MOVEFILE_WRITE_THROUGH)
        }
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}
