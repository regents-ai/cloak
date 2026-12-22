//! Self-hosted `marimoHub` connector contract (Notebooks Release Cut 2):
//! explicit user/org HTTPS URL (never silently redirecting to hosted molab),
//! cross-platform owner-only `0600` token fallback (`hub-token.owner-only.json`,
//! `Zeroize` Drop + redacted `Debug`, explicitly disclosed as non-vault-encrypted),
//! `<= 3600s` external JWT TTL enforcement, explicit disclosure preview excluding
//! env/secret/cache files, ETag/`If-Match` + exclusive-editor conflict state machine,
//! and human-approved `NotebookPublishProposal` lifecycle.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::app_platform::{read_bounded_json, reject_symlink_path};
use crate::integration_kit::TypedStore;
use crate::science::ScienceError;
use crate::security_profile::SecurityProfile;
use crate::storage;
use crate::taskmarket::{ArtifactLeakScan, scan_for_disclosure, sha256_hex_bytes};

pub const MAX_HUB_EXTERNAL_JWT_TTL_SECS: u32 = 3_600;
const MAX_HUB_TOKEN_BYTES: usize = 4_096;
const FORBIDDEN_SILENT_HOSTED_SAAS_HOSTS: &[&str] = &["molab.marimo.io", "marimo.app"];

pub const HUB_EXCLUDED_PATTERNS: &[&str] = &[
    ".env", ".env.*", ".venv/", "venv/", "__pycache__/", ".git/",
    "hub-token.owner-only.json", "*.seal", "*.cloakvault", "*.pem", "*.key", "id_rsa", "id_ed25519",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarimoHubConfig {
    pub hub_url: String,
    pub default_project: String,
    pub token_ttl_secs: u32,
    pub stores_hub_refresh_token: bool,
    pub configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<DateTime<Utc>>,
}

impl Default for MarimoHubConfig {
    fn default() -> Self {
        Self {
            hub_url: String::new(), default_project: String::new(),
            token_ttl_secs: MAX_HUB_EXTERNAL_JWT_TTL_SECS, stores_hub_refresh_token: false,
            configured: false, token_hint: None, updated_at: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OwnerOnlyHubTokenRecord { hub_url: String, token: String, ttl_secs: u32, updated_at: DateTime<Utc> }

impl fmt::Debug for OwnerOnlyHubTokenRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnerOnlyHubTokenRecord")
            .field("hub_url", &self.hub_url).field("token", &"[REDACTED]")
            .field("ttl_secs", &self.ttl_secs).field("updated_at", &self.updated_at).finish()
    }
}

impl Drop for OwnerOnlyHubTokenRecord {
    fn drop(&mut self) { self.token.zeroize(); }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubDisclosurePreview {
    pub hub_url: String,
    pub remote_project: String,
    pub included_files: Vec<String>,
    pub excluded_files: Vec<String>,
    pub excluded_patterns: Vec<String>,
    pub dependencies: Vec<String>,
    pub payload_sha256: String,
    pub byte_len: usize,
    pub leak_scan: ArtifactLeakScan,
    pub ready_for_publish: bool,
    pub disclosure_notice: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubExclusiveEditorLock {
    pub holder_label: String,
    pub session_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HubConflictChoice {
    KeepLocal, KeepRemote, ManualMerge, Cancel, TakeOverPreservingOther, StartTemporaryPrivateRuntime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum HubSyncPrecondition {
    CleanFastForward { if_match_etag: Option<String> },
    ConflictDiffRequired {
        local_document_revision: u64,
        base_etag: Option<String>,
        live_remote_etag: String,
        choices: Vec<HubConflictChoice>,
        honesty_notice: String,
    },
    ExclusiveEditorTakeoverRequired {
        holder_label: String,
        session_id: String,
        choices: Vec<HubConflictChoice>,
        honesty_notice: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotebookPublishStatus { #[default] Prepared, Approved, Dismissed }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotebookPublishProposal {
    pub proposal_id: String,
    pub document_id: String,
    pub hub_url: String,
    pub remote_project: String,
    pub payload_sha256: String,
    pub local_document_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_remote_etag: Option<String>,
    pub proposed_by: String,
    pub status: NotebookPublishStatus,
    pub disclosure: HubDisclosurePreview,
    pub transport_note: String,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<DateTime<Utc>>,
}

pub fn validate_self_hosted_hub_url(raw: &str) -> Result<String, ScienceError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 512 {
        return Err(ScienceError::InvalidState("marimoHub URL must be 1..=512 characters".into()));
    }
    let parsed = Url::parse(trimmed).map_err(|e| ScienceError::InvalidState(format!("invalid marimoHub URL: {e}")))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ScienceError::UnsafePath("marimoHub URL must not embed credentials in userinfo".into()));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(ScienceError::UnsafePath("marimoHub base URL must not contain query parameters or fragments".into()));
    }
    let host = parsed.host_str().ok_or_else(|| ScienceError::InvalidState("marimoHub URL missing host".into()))?.to_ascii_lowercase();
    if FORBIDDEN_SILENT_HOSTED_SAAS_HOSTS.iter().any(|h| host == *h || host.ends_with(&format!(".{h}"))) {
        return Err(ScienceError::NetworkGateBlocked(format!(
            "Refusing hosted SaaS '{host}'; connect an explicit self-hosted marimoHub URL controlled by you or your organization."
        )));
    }
    let is_loopback = matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]");
    match parsed.scheme() {
        "https" => Ok(trimmed.to_string()),
        "http" if is_loopback => Ok(trimmed.to_string()),
        other => Err(ScienceError::NetworkGateBlocked(format!(
            "marimoHub requires HTTPS (got '{other}://'); plaintext HTTP is allowed only for local loopback self-hosting."
        ))),
    }
}

pub fn ensure_hub_egress_allowed(security_profile: SecurityProfile, offline_enforced: bool) -> Result<(), ScienceError> {
    if offline_enforced || security_profile != SecurityProfile::PrivateCloud {
        return Err(ScienceError::NetworkGateBlocked(
            "Self-hosted marimoHub sync requires All modes (PrivateCloud) with Strict Offline Session off.".into(),
        ));
    }
    Ok(())
}

pub fn is_hub_excluded_path(rel_path: &str) -> bool {
    rel_path.replace('\\', "/").to_ascii_lowercase().split('/').filter(|s| !s.is_empty()).any(|seg| {
        matches!(seg, ".env" | ".venv" | "venv" | "__pycache__" | ".git" | "hub-token.owner-only.json" | "id_rsa" | "id_ed25519")
            || seg.starts_with(".env.")
            || [".seal", ".cloakvault", ".pem", ".key"].iter().any(|ext| seg.ends_with(ext))
    })
}

pub fn evaluate_hub_sync_precondition(
    local_document_revision: u64,
    base_remote_etag: Option<&str>,
    live_remote_etag: Option<&str>,
    local_dirty: bool,
    exclusive_lock: Option<&HubExclusiveEditorLock>,
) -> HubSyncPrecondition {
    if let Some(lock) = exclusive_lock {
        return HubSyncPrecondition::ExclusiveEditorTakeoverRequired {
            holder_label: lock.holder_label.clone(), session_id: lock.session_id.clone(),
            choices: vec![
                HubConflictChoice::Cancel, HubConflictChoice::TakeOverPreservingOther,
                HubConflictChoice::StartTemporaryPrivateRuntime,
            ],
            honesty_notice: format!(
                "Another editor ({}) holds an exclusive marimoHub lock. Choose Cancel, Take Over (preserving their copy), or start a temporary non-persisting runtime.",
                lock.holder_label
            ),
        };
    }
    fn clean(s: Option<&str>) -> Option<&str> { s.map(str::trim).filter(|v| !v.is_empty()) }
    let base_clean = clean(base_remote_etag);
    if let Some(live) = clean(live_remote_etag) {
        if base_clean.map_or(true, |b| b != live) && local_dirty {
            return HubSyncPrecondition::ConflictDiffRequired {
                local_document_revision, base_etag: base_clean.map(str::to_string), live_remote_etag: live.to_string(),
                choices: vec![HubConflictChoice::KeepLocal, HubConflictChoice::KeepRemote, HubConflictChoice::ManualMerge],
                honesty_notice: "Remote marimoHub ETag changed since your last sync. Cloak will never silently overwrite or pick newest-by-timestamp; inspect the diff first.".into(),
            };
        }
        return HubSyncPrecondition::CleanFastForward { if_match_etag: Some(live.to_string()) };
    }
    HubSyncPrecondition::CleanFastForward { if_match_etag: base_clean.map(str::to_string) }
}

#[allow(clippy::too_many_arguments)]
pub fn build_hub_disclosure_preview(
    hub_url: &str, remote_project: &str, notebook_source: &str, supporting_paths: &[String],
    dependencies: &[String], private_terms: &[String], private_corpus: &[(String, String)],
) -> Result<HubDisclosurePreview, ScienceError> {
    let clean_url = validate_self_hosted_hub_url(hub_url)?;
    let clean_proj = remote_project.trim();
    if clean_proj.is_empty() || clean_proj.len() > 160 {
        return Err(ScienceError::InvalidState("remoteProject must be 1..=160 characters".into()));
    }
    let (mut included, mut excluded) = (vec!["notebook.py".to_string()], Vec::new());
    for trimmed in supporting_paths.iter().map(|p| p.trim()).filter(|s| !s.is_empty()) {
        if is_hub_excluded_path(trimmed) { excluded.push(trimmed.to_string()); } else { included.push(trimmed.to_string()); }
    }
    let canonical = format!("hub={clean_url}\nproject={clean_proj}\nfiles={included:?}\ndeps={dependencies:?}\n---\n{notebook_source}");
    let leak_scan = scan_for_disclosure(canonical.as_bytes(), private_terms, private_corpus);
    let ready = leak_scan.secret_count == 0 && leak_scan.private_term_hits.is_empty() && leak_scan.corpus_overlap_hits.is_empty();
    Ok(HubDisclosurePreview {
        hub_url: clean_url, remote_project: clean_proj.into(), included_files: included, excluded_files: excluded,
        excluded_patterns: HUB_EXCLUDED_PATTERNS.iter().map(|s| (*s).into()).collect(),
        dependencies: dependencies.to_vec(), payload_sha256: sha256_hex_bytes(canonical.as_bytes()),
        byte_len: notebook_source.len(), leak_scan, ready_for_publish: ready,
        disclosure_notice: "Source and listed files leave your Mac only after explicit approval. Python kernel RAM is never synced to marimoHub; .env, .venv, .seal, .cloakvault, and private key files are excluded automatically.".into(),
    })
}

fn hub_path(data_dir: &Path, name: &str) -> PathBuf { data_dir.join("notebooks").join(name) }

pub fn load_hub_config(data_dir: &Path) -> MarimoHubConfig {
    let mut cfg: MarimoHubConfig = TypedStore::new(hub_path(data_dir, "hub-config.json"))
        .load_read_only().unwrap_or_default();
    let tok_path = hub_path(data_dir, "hub-token.owner-only.json");
    cfg.token_hint = (reject_symlink_path(&tok_path).is_ok() && tok_path.is_file()).then(|| {
        read_bounded_json::<OwnerOnlyHubTokenRecord>(&tok_path, 16_384).ok().flatten()
            .map(|r| format!(
                "Owner-only 0600 token file saved {} (TTL ≤ {}s · not vault-encrypted)",
                r.updated_at.format("%Y-%m-%d"), r.ttl_secs,
            ))
            .unwrap_or_else(|| "Owner-only 0600 token file saved locally (not vault-encrypted)".into())
    });
    cfg.stores_hub_refresh_token = false;
    cfg
}

pub fn configure_hub(
    data_dir: &Path, hub_url: &str, default_project: &str, token_ttl_secs: u32, raw_token: Option<&str>,
) -> Result<MarimoHubConfig, ScienceError> {
    let clean_url = validate_self_hosted_hub_url(hub_url)?;
    if token_ttl_secs == 0 || token_ttl_secs > MAX_HUB_EXTERNAL_JWT_TTL_SECS {
        return Err(ScienceError::InvalidState(format!(
            "marimoHub external token TTL must be 1..={MAX_HUB_EXTERNAL_JWT_TTL_SECS} seconds (1 hour max; no Hub refresh-token storage)."
        )));
    }
    let clean_project = default_project.trim();
    if clean_project.len() > 160 {
        return Err(ScienceError::InvalidState("defaultProject must be <= 160 characters".into()));
    }
    let jerr = |e: std::io::Error| ScienceError::JournalPersistence(e.to_string());
    storage::make_owner_only_dir(&data_dir.join("notebooks")).map_err(jerr)?;
    let now = Utc::now();
    if let Some(tok_raw) = raw_token.map(str::trim).filter(|s| !s.is_empty()) {
        let secret = Zeroizing::new(tok_raw.to_string());
        if secret.len() > MAX_HUB_TOKEN_BYTES || secret.chars().any(char::is_control) {
            return Err(ScienceError::InvalidState("marimoHub token must be 1..=4096 printable bytes".into()));
        }
        let tok_path = hub_path(data_dir, "hub-token.owner-only.json");
        reject_symlink_path(&tok_path).map_err(|e| ScienceError::UnsafePath(e.to_string()))?;
        let rec = OwnerOnlyHubTokenRecord {
            hub_url: clean_url.clone(), token: secret.as_str().to_string(), ttl_secs: token_ttl_secs, updated_at: now,
        };
        let encoded = Zeroizing::new(serde_json::to_vec_pretty(&rec).map_err(|e| ScienceError::JournalPersistence(e.to_string()))?);
        storage::write_owner_only_atomically(&tok_path, encoded.as_slice()).map_err(jerr)?;
        let legacy = hub_path(data_dir, "hub-token.seal");
        if reject_symlink_path(&legacy).is_ok() && legacy.is_file() { let _ = fs::remove_file(&legacy); }
    }
    let cfg = MarimoHubConfig {
        hub_url: clean_url, default_project: clean_project.into(), token_ttl_secs,
        stores_hub_refresh_token: false, configured: true, token_hint: None, updated_at: Some(now),
    };
    TypedStore::<MarimoHubConfig>::new(hub_path(data_dir, "hub-config.json"))
        .mutate(|slot| { *slot = cfg; Ok(()) }).map_err(jerr)?;
    Ok(load_hub_config(data_dir))
}

pub fn clear_hub_token(data_dir: &Path) -> Result<MarimoHubConfig, ScienceError> {
    for name in ["hub-token.owner-only.json", "hub-token.seal"] {
        let tok_path = hub_path(data_dir, name);
        reject_symlink_path(&tok_path).map_err(|e| ScienceError::UnsafePath(e.to_string()))?;
        if tok_path.exists() {
            fs::remove_file(&tok_path).map_err(|e| ScienceError::JournalPersistence(e.to_string()))?;
        }
    }
    Ok(load_hub_config(data_dir))
}
