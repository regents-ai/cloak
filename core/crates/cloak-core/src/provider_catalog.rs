//! Ed25519-signed versioned provider/model catalog (`ring`), dual-key rotation,
//! anti-rollback monotonic revisions, origin allowlist enforcement, and offline fallback.

use std::fs;
use std::path::{Path, PathBuf};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use crate::provider_registry::{BUNDLED_PROVIDER_CATALOG_JSON, ProviderDefinition, ProviderRegistry};
use crate::security_profile::SecurityProfile;
use crate::storage::{make_owner_only_dir, write_owner_only_atomically};

pub const CATALOG_SIGN_DOMAIN: &[u8] = b"regents-cloak-catalog-v1\n";
pub const MAX_CATALOG_BYTES: usize = 2 * 1024 * 1024;
pub const CATALOG_SIGNING_PUBKEYS_ED25519: [[u8; 32]; 2] = [
    [0x3b,0x6a,0x27,0xbc,0xce,0xb6,0xa4,0x2d,0x62,0xa3,0xa8,0xd0,0x2a,0x6f,0x0d,0x73,0x65,0x32,0x15,0x77,0x1d,0xe2,0x43,0xa6,0x3a,0xc0,0x48,0xa1,0x8b,0x59,0xda,0x29],
    [0u8; 32],
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CatalogPricing { pub input_usd_per_mtok: Option<f64>, pub output_usd_per_mtok: Option<f64>, #[serde(default)] pub cached_input_usd_per_mtok: Option<f64> }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CatalogModelEntry {
    pub stable_id: String, pub upstream_model_id: String, pub provider_id: String, pub serving_provider: String,
    #[serde(default)] pub gateway: Option<String>, #[serde(default)] pub host_class: Option<String>,
    pub display_name: String, pub context_window: u64, pub max_output: u64,
    #[serde(default)] pub modalities: Vec<String>, #[serde(default)] pub tools: bool,
    #[serde(default)] pub reasoning: bool, #[serde(default)] pub pricing: Option<CatalogPricing>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct SignedCatalog {
    pub schema_version: u32, pub catalog_revision: String, pub generated_at: String, pub expires_at: String,
    pub providers: Vec<ProviderDefinition>, pub models: Vec<CatalogModelEntry>,
}
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CatalogError {
    #[error("remote catalog fetch blocked by SecurityProfile ({0:?})")] ProfileBlocked(SecurityProfile),
    #[error("catalog exceeds {MAX_CATALOG_BYTES} bytes")] TooLarge,
    #[error("invalid catalog JSON: {0}")] InvalidJson(String),
    #[error("unsupported catalog schema version {0}")] UnsupportedSchema(u32),
    #[error("catalog signature verification failed")] InvalidSignature,
    #[error("catalog revision rollback rejected: incoming '{incoming}' <= current '{current}'")] RevisionRollback { incoming: String, current: String },
    #[error("catalog entry '{0}' violates compiled origin allowlist: '{1}'")] UnallowlistedOrigin(String, String),
    #[error("invalid catalog pricing or bounds for '{0}'")] InvalidBounds(String),
    #[error("catalog storage error: {0}")] Storage(String),
}

impl SignedCatalog {
    pub fn bundled() -> Self { serde_json::from_str(BUNDLED_PROVIDER_CATALOG_JSON).expect("bundled provider-catalog.v1.json valid") }
    pub fn model_for(&self, provider_id: &str, upstream_model_id: &str) -> Option<&CatalogModelEntry> {
        self.models.iter().find(|m| m.provider_id == provider_id && m.upstream_model_id.eq_ignore_ascii_case(upstream_model_id))
    }
    pub fn validate_invariants(&self) -> Result<(), CatalogError> {
        if self.schema_version != 1 { return Err(CatalogError::UnsupportedSchema(self.schema_version)); }
        if self.providers.is_empty() || self.catalog_revision.trim().is_empty() { return Err(CatalogError::InvalidBounds("empty providers or revision".into())); }
        for p in &self.providers {
            let compiled = ProviderRegistry::compiled_origins_for(&p.id).ok_or_else(|| CatalogError::UnallowlistedOrigin(p.id.clone(), p.base_url.clone()))?;
            for o in &p.allowed_origins { if !compiled.contains(&o.as_str()) { return Err(CatalogError::UnallowlistedOrigin(p.id.clone(), o.clone())); } }
        }
        for m in &self.models {
            if let Some(ref p) = m.pricing {
                for r in [p.input_usd_per_mtok, p.output_usd_per_mtok, p.cached_input_usd_per_mtok].into_iter().flatten() {
                    if !r.is_finite() || r < 0.0 { return Err(CatalogError::InvalidBounds(m.stable_id.clone())); }
                }
            }
        }
        Ok(())
    }
}

pub fn catalog_signing_message(canonical_json: &[u8]) -> Vec<u8> {
    [CATALOG_SIGN_DOMAIN, canonical_json].concat()
}
pub fn verify_catalog_signature(canonical_json: &[u8], sig_bytes: &[u8], pubkeys: &[[u8; 32]; 2]) -> Result<(), CatalogError> {
    if canonical_json.len() > MAX_CATALOG_BYTES || sig_bytes.len() != 64 { return Err(CatalogError::InvalidSignature); }
    let msg = catalog_signing_message(canonical_json);
    for pk in pubkeys {
        if !pk.iter().all(|&b| b == 0) && UnparsedPublicKey::new(&ED25519, pk).verify(&msg, sig_bytes).is_ok() { return Ok(()); }
    }
    Err(CatalogError::InvalidSignature)
}
pub fn verify_catalog_bytes(canonical_json: &[u8], sig_b64_or_raw: &[u8], pubkeys: &[[u8; 32]; 2], min_revision: Option<&str>) -> Result<SignedCatalog, CatalogError> {
    if canonical_json.len() > MAX_CATALOG_BYTES { return Err(CatalogError::TooLarge); }
    let sig = if sig_b64_or_raw.len() == 64 { sig_b64_or_raw.to_vec() } else {
        B64.decode(std::str::from_utf8(sig_b64_or_raw).map_err(|_| CatalogError::InvalidSignature)?.trim()).map_err(|_| CatalogError::InvalidSignature)?
    };
    verify_catalog_signature(canonical_json, &sig, pubkeys)?;
    let catalog: SignedCatalog = serde_json::from_slice(canonical_json).map_err(|e| CatalogError::InvalidJson(e.to_string()))?;
    catalog.validate_invariants()?;
    if let Some(cur) = min_revision && catalog.catalog_revision.as_str() <= cur {
        return Err(CatalogError::RevisionRollback { incoming: catalog.catalog_revision, current: cur.into() });
    }
    Ok(catalog)
}

pub struct CatalogStore { cache_dir: PathBuf, pubkeys: [[u8; 32]; 2] }
impl CatalogStore {
    pub fn new(data_dir: &Path) -> Self { Self::with_pubkeys(data_dir, CATALOG_SIGNING_PUBKEYS_ED25519) }
    pub fn with_pubkeys(data_dir: &Path, pubkeys: [[u8; 32]; 2]) -> Self { Self { cache_dir: data_dir.join("catalog"), pubkeys } }
    /// Strict SecurityProfile gate: 0 remote catalog network calls under `LocalOnly` or `AnonCloud`.
    pub const fn may_fetch_remote(profile: SecurityProfile) -> bool { matches!(profile, SecurityProfile::PrivateCloud) }
    pub fn require_remote_allowed(profile: SecurityProfile) -> Result<(), CatalogError> {
        Self::may_fetch_remote(profile).then_some(()).ok_or(CatalogError::ProfileBlocked(profile))
    }
    fn paths(&self) -> (PathBuf, PathBuf) { (self.cache_dir.join("provider-catalog.v1.json"), self.cache_dir.join("provider-catalog.v1.sig")) }
    pub fn load_verified(&self) -> SignedCatalog {
        let bundled = SignedCatalog::bundled();
        let (jp, sp) = self.paths();
        if let (Ok(raw), Ok(sig)) = (fs::read(jp), fs::read(sp))
            && let Ok(cached) = verify_catalog_bytes(&raw, &sig, &self.pubkeys, Some(&bundled.catalog_revision)) { return cached; }
        bundled
    }
    pub fn verify_and_store(&self, canonical_json: &[u8], sig_bytes: &[u8]) -> Result<SignedCatalog, CatalogError> {
        let cur = self.load_verified();
        let verified = verify_catalog_bytes(canonical_json, sig_bytes, &self.pubkeys, Some(&cur.catalog_revision))?;
        make_owner_only_dir(&self.cache_dir).map_err(|e| CatalogError::Storage(e.to_string()))?;
        let (jp, sp) = self.paths();
        write_owner_only_atomically(&jp, canonical_json).map_err(|e| CatalogError::Storage(e.to_string()))?;
        write_owner_only_atomically(&sp, sig_bytes).map_err(|e| CatalogError::Storage(e.to_string()))?;
        Ok(verified)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{rand::SystemRandom, signature::{Ed25519KeyPair, KeyPair}};
    #[test]
    fn ed25519_verification_tamper_rollback_allowlist_and_profile_gate() {
        assert!(!CatalogStore::may_fetch_remote(SecurityProfile::LocalOnly) && !CatalogStore::may_fetch_remote(SecurityProfile::AnonCloud) && CatalogStore::may_fetch_remote(SecurityProfile::PrivateCloud));
        assert!(matches!(CatalogStore::require_remote_allowed(SecurityProfile::LocalOnly), Err(CatalogError::ProfileBlocked(_))));
        let dir = tempfile::tempdir().unwrap();
        let kp = Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap().as_ref()).unwrap();
        let mut pk = [0u8; 32]; pk.copy_from_slice(kp.public_key().as_ref());
        let store = CatalogStore::with_pubkeys(dir.path(), [pk, [0u8; 32]]);
        assert_eq!(store.load_verified().catalog_revision, "2026-12-09.1");
        let mut next = SignedCatalog::bundled(); next.catalog_revision = "2026-12-10.1".into();
        let bytes = serde_json::to_vec(&next).unwrap(); let sig = kp.sign(&catalog_signing_message(&bytes));
        assert_eq!(store.verify_and_store(&bytes, sig.as_ref()).unwrap().catalog_revision, "2026-12-10.1");
        assert_eq!(store.load_verified().catalog_revision, "2026-12-10.1");
        let mut tampered = bytes.clone(); tampered[10] ^= 0x01;
        assert_eq!(store.verify_and_store(&tampered, sig.as_ref()), Err(CatalogError::InvalidSignature));
        let mut older = SignedCatalog::bundled(); older.catalog_revision = "2026-12-09.9".into();
        let ob = serde_json::to_vec(&older).unwrap(); let os = kp.sign(&catalog_signing_message(&ob));
        assert!(matches!(store.verify_and_store(&ob, os.as_ref()), Err(CatalogError::RevisionRollback { .. })));
        let mut evil = SignedCatalog::bundled(); evil.catalog_revision = "2026-12-11.1".into();
        evil.providers[0].allowed_origins.push("https://evil.example".into());
        let eb = serde_json::to_vec(&evil).unwrap(); let es = kp.sign(&catalog_signing_message(&eb));
        assert!(matches!(store.verify_and_store(&eb, es.as_ref()), Err(CatalogError::UnallowlistedOrigin(..))));
    }
}
