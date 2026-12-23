//! Ed25519-signed versioned provider/model catalog (`ring`), dual-key rotation,
//! anti-rollback monotonic revisions, origin allowlist enforcement, and offline fallback.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use chrono::{DateTime, Utc};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use crate::provider_registry::{
    BUNDLED_PROVIDER_CATALOG_JSON, ModelStyleTag, ProviderDefinition, ProviderRegistry,
};
use crate::security_profile::SecurityProfile;
use crate::storage::{make_owner_only_dir, write_owner_only_atomically};

pub const CATALOG_SIGN_DOMAIN: &[u8] = b"regents-cloak-catalog-v1\n";
pub const MAX_CATALOG_BYTES: usize = 2 * 1024 * 1024;
pub const CATALOG_TRUST_GENERATION: u32 = 2;
/// Retired public key derived from the deterministic `[0u8; 32]` Ed25519 seed.
/// Unconditionally rejected by production verifiers (`TR-03`).
pub const RETIRED_ZERO_SEED_PUBKEY_ED25519: [u8; 32] = [
    0x3b,0x6a,0x27,0xbc,0xce,0xb6,0xa4,0x2d,0x62,0xa3,0xa8,0xd0,0x2a,0x6f,0x0d,0x73,
    0x65,0x32,0x15,0x77,0x1d,0xe2,0x43,0xa6,0x3a,0xc0,0x48,0xa1,0x8b,0x59,0xda,0x29,
];
/// Compiled production catalog verification key slots.
/// Fail-closed (`[0u8; 32]` = unprovisioned) until populated by an independently authenticated
/// offline-root release bootstrap; never contains `RETIRED_ZERO_SEED_PUBKEY_ED25519`.
pub const CATALOG_SIGNING_PUBKEYS_ED25519: [[u8; 32]; 2] = [[0u8; 32], [0u8; 32]];
pub fn is_production_accepted_pubkey(pk: &[u8; 32]) -> bool {
    !pk.iter().all(|&b| b == 0) && pk != &RETIRED_ZERO_SEED_PUBKEY_ED25519
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CatalogPricing { pub input_usd_per_mtok: Option<f64>, pub output_usd_per_mtok: Option<f64>, #[serde(default)] pub cached_input_usd_per_mtok: Option<f64> }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct CatalogModelEntry {
    pub stable_id: String, pub upstream_model_id: String, pub provider_id: String, pub serving_provider: String,
    #[serde(default)] pub gateway: Option<String>, #[serde(default)] pub host_class: Option<String>,
    pub display_name: String, pub context_window: u64, pub max_output: u64,
    #[serde(default)] pub modalities: Vec<String>, #[serde(default)] pub tools: bool,
    #[serde(default)] pub reasoning: bool, #[serde(default)] pub pricing: Option<CatalogPricing>,
    #[serde(default)] pub model_style: ModelStyleTag,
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
    #[error("catalog expired at '{expires_at}'")] Expired { expires_at: String },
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
        DateTime::parse_from_rfc3339(self.expires_at.trim())
            .map_err(|_| CatalogError::InvalidBounds("invalid expiresAt timestamp".into()))?;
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
        if is_production_accepted_pubkey(pk) && UnparsedPublicKey::new(&ED25519, pk).verify(&msg, sig_bytes).is_ok() { return Ok(()); }
    }
    Err(CatalogError::InvalidSignature)
}
/// Compares catalog revisions numerically across `.`, `-`, and `_` segments so `2026-12-09.10 > 2026-12-09.2`.
pub fn compare_catalog_revisions(a: &str, b: &str) -> Ordering {
    let pa: Vec<&str> = a.trim().split(['.', '-', '_']).collect();
    let pb: Vec<&str> = b.trim().split(['.', '-', '_']).collect();
    for (sa, sb) in pa.iter().zip(pb.iter()) {
        let ord = match (sa.parse::<u64>(), sb.parse::<u64>()) {
            (Ok(na), Ok(nb)) => na.cmp(&nb),
            _ => sa.cmp(sb),
        };
        if ord != Ordering::Equal { return ord; }
    }
    pa.len().cmp(&pb.len())
}

pub fn verify_catalog_bytes(canonical_json: &[u8], sig_b64_or_raw: &[u8], pubkeys: &[[u8; 32]; 2], min_revision: Option<&str>) -> Result<SignedCatalog, CatalogError> {
    verify_catalog_bytes_at(canonical_json, sig_b64_or_raw, pubkeys, min_revision, Utc::now())
}

pub fn verify_catalog_bytes_at(
    canonical_json: &[u8], sig_b64_or_raw: &[u8], pubkeys: &[[u8; 32]; 2], min_revision: Option<&str>, now: DateTime<Utc>,
) -> Result<SignedCatalog, CatalogError> {
    if canonical_json.len() > MAX_CATALOG_BYTES { return Err(CatalogError::TooLarge); }
    let sig = if sig_b64_or_raw.len() == 64 { sig_b64_or_raw.to_vec() } else {
        B64.decode(std::str::from_utf8(sig_b64_or_raw).map_err(|_| CatalogError::InvalidSignature)?.trim()).map_err(|_| CatalogError::InvalidSignature)?
    };
    verify_catalog_signature(canonical_json, &sig, pubkeys)?;
    let catalog: SignedCatalog = serde_json::from_slice(canonical_json).map_err(|e| CatalogError::InvalidJson(e.to_string()))?;
    catalog.validate_invariants()?;
    let expires = DateTime::parse_from_rfc3339(catalog.expires_at.trim())
        .map_err(|_| CatalogError::InvalidBounds("invalid expiresAt timestamp".into()))?
        .with_timezone(&Utc);
    if expires <= now {
        return Err(CatalogError::Expired { expires_at: catalog.expires_at });
    }
    if let Some(cur) = min_revision && compare_catalog_revisions(&catalog.catalog_revision, cur) != Ordering::Greater {
        return Err(CatalogError::RevisionRollback { incoming: catalog.catalog_revision, current: cur.into() });
    }
    Ok(catalog)
}

pub(crate) fn read_stored_min_revision(floor_path: &Path, from_bundle: Option<String>) -> Option<String> {
    let from_floor = fs::read_to_string(floor_path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let from_bundle = from_bundle.filter(|s| !s.trim().is_empty());
    match (from_floor, from_bundle) {
        (Some(a), Some(b)) => Some(if compare_catalog_revisions(&a, &b) == Ordering::Greater { a } else { b }),
        (a, b) => a.or(b),
    }
}

pub(crate) fn max_catalog_revision(saved: Option<String>, current_rev: &str) -> String {
    match saved {
        Some(s) if compare_catalog_revisions(&s, current_rev) == Ordering::Greater => s,
        _ => current_rev.to_string(),
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredCatalogBundle {
    #[serde(default)] trust_generation: u32,
    #[serde(default)] min_revision: Option<String>,
    catalog_b64: String,
    sig_b64: String,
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
    fn bundle_path(&self) -> PathBuf { self.cache_dir.join("provider-catalog.v1.bundle.json") }
    fn min_revision_path(&self) -> PathBuf { self.cache_dir.join("provider-catalog.gen2.min-revision") }
    fn stored_min_revision(&self) -> Option<String> {
        let from_bundle = fs::read(self.bundle_path()).ok()
            .and_then(|b| serde_json::from_slice::<StoredCatalogBundle>(&b).ok())
            .filter(|b| b.trust_generation >= CATALOG_TRUST_GENERATION)
            .and_then(|b| b.min_revision);
        read_stored_min_revision(&self.min_revision_path(), from_bundle)
    }
    fn effective_min_revision(&self, current_rev: &str) -> String {
        max_catalog_revision(self.stored_min_revision(), current_rev)
    }
    /// Loads the cached signed catalog ONLY if it belongs to `CATALOG_TRUST_GENERATION`,
    /// passes signature/expiry/invariant verification, exceeds the bundled revision, AND is
    /// not older than the persisted generation-2 anti-rollback floor (`TR-03`, `TR-04`).
    pub fn load_verified(&self) -> SignedCatalog {
        let bundled = SignedCatalog::bundled();
        let saved_floor = self.stored_min_revision();
        if let Ok(bundle_raw) = fs::read(self.bundle_path())
            && let Ok(bundle) = serde_json::from_slice::<StoredCatalogBundle>(&bundle_raw)
            && bundle.trust_generation >= CATALOG_TRUST_GENERATION
            && let (Ok(raw), Ok(sig)) = (B64.decode(bundle.catalog_b64.trim()), B64.decode(bundle.sig_b64.trim()))
            && let Ok(cached) = verify_catalog_bytes(&raw, &sig, &self.pubkeys, Some(&bundled.catalog_revision))
            && saved_floor.as_deref().is_none_or(|f| compare_catalog_revisions(&cached.catalog_revision, f) != Ordering::Less)
        {
            return cached;
        }
        bundled
    }
    pub fn verify_and_store(&self, canonical_json: &[u8], sig_bytes: &[u8]) -> Result<SignedCatalog, CatalogError> {
        let cur = self.load_verified();
        let floor = self.effective_min_revision(&cur.catalog_revision);
        let verified = verify_catalog_bytes(canonical_json, sig_bytes, &self.pubkeys, Some(&floor))?;
        make_owner_only_dir(&self.cache_dir).map_err(|e| CatalogError::Storage(e.to_string()))?;
        let bundle = StoredCatalogBundle {
            trust_generation: CATALOG_TRUST_GENERATION,
            min_revision: Some(verified.catalog_revision.clone()),
            catalog_b64: B64.encode(canonical_json),
            sig_b64: B64.encode(sig_bytes),
        };
        let bundle_bytes = serde_json::to_vec(&bundle).map_err(|e| CatalogError::Storage(e.to_string()))?;
        write_owner_only_atomically(&self.bundle_path(), &bundle_bytes).map_err(|e| CatalogError::Storage(e.to_string()))?;
        write_owner_only_atomically(&self.min_revision_path(), verified.catalog_revision.as_bytes()).map_err(|e| CatalogError::Storage(e.to_string()))?;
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
        assert_eq!(store.load_verified().catalog_revision, SignedCatalog::bundled().catalog_revision);
        let mut next = SignedCatalog::bundled(); next.catalog_revision = "2099-01-10.1".into();
        let bytes = serde_json::to_vec(&next).unwrap(); let sig = kp.sign(&catalog_signing_message(&bytes));
        assert_eq!(store.verify_and_store(&bytes, sig.as_ref()).unwrap().catalog_revision, "2099-01-10.1");
        assert_eq!(store.load_verified().catalog_revision, "2099-01-10.1");
        let mut tampered = bytes.clone(); tampered[10] ^= 0x01;
        assert_eq!(store.verify_and_store(&tampered, sig.as_ref()), Err(CatalogError::InvalidSignature));
        let mut older = SignedCatalog::bundled(); older.catalog_revision = "2099-01-09.9".into();
        let ob = serde_json::to_vec(&older).unwrap(); let os = kp.sign(&catalog_signing_message(&ob));
        assert!(matches!(store.verify_and_store(&ob, os.as_ref()), Err(CatalogError::RevisionRollback { .. })));
        let mut evil = SignedCatalog::bundled(); evil.catalog_revision = "2099-01-11.1".into();
        evil.providers[0].allowed_origins.push("https://evil.example".into());
        let eb = serde_json::to_vec(&evil).unwrap(); let es = kp.sign(&catalog_signing_message(&eb));
        assert!(matches!(store.verify_and_store(&eb, es.as_ref()), Err(CatalogError::UnallowlistedOrigin(..))));

        // Numeric dot-separated revision comparison: .10 > .2.
        let mut r2 = SignedCatalog::bundled(); r2.catalog_revision = "2099-01-10.2".into();
        let r2b = serde_json::to_vec(&r2).unwrap(); let r2s = kp.sign(&catalog_signing_message(&r2b));
        assert_eq!(store.verify_and_store(&r2b, r2s.as_ref()).unwrap().catalog_revision, "2099-01-10.2");
        let mut r10 = SignedCatalog::bundled(); r10.catalog_revision = "2099-01-10.10".into();
        let r10b = serde_json::to_vec(&r10).unwrap(); let r10s = kp.sign(&catalog_signing_message(&r10b));
        assert_eq!(store.verify_and_store(&r10b, r10s.as_ref()).unwrap().catalog_revision, "2099-01-10.10");
        // Expired catalog is rejected even with valid signature.
        let mut expired = SignedCatalog::bundled();
        expired.catalog_revision = "2099-01-10.11".into();
        expired.expires_at = "2020-01-01T00:00:00Z".into();
        let exb = serde_json::to_vec(&expired).unwrap(); let exs = kp.sign(&catalog_signing_message(&exb));
        assert!(matches!(store.verify_and_store(&exb, exs.as_ref()), Err(CatalogError::Expired { .. })));
        // Deleting the cached bundle does not lower the anti-rollback floor.
        fs::remove_file(store.bundle_path()).unwrap();
        assert!(matches!(store.verify_and_store(&r2b, r2s.as_ref()), Err(CatalogError::RevisionRollback { .. })));
        // Read-path rollback check: placing an older signed bundle (r2 < floor r10) on disk is ignored on load_verified!
        let stale_bundle = serde_json::to_vec(&StoredCatalogBundle {
            trust_generation: CATALOG_TRUST_GENERATION,
            min_revision: Some("2099-01-10.2".into()),
            catalog_b64: B64.encode(&r2b),
            sig_b64: B64.encode(r2s.as_ref()),
        }).unwrap();
        fs::write(store.bundle_path(), stale_bundle).unwrap();
        assert_eq!(store.load_verified().catalog_revision, SignedCatalog::bundled().catalog_revision, "read path must enforce durable min-revision floor");
        // Retired zero-seed Ed25519 key MUST be rejected unconditionally even with a valid signature (TR-03).
        let zero_kp = Ed25519KeyPair::from_seed_unchecked(&[0u8; 32]).unwrap();
        let mut zero_pk = [0u8; 32]; zero_pk.copy_from_slice(zero_kp.public_key().as_ref());
        assert_eq!(zero_pk, RETIRED_ZERO_SEED_PUBKEY_ED25519);
        assert!(!is_production_accepted_pubkey(&zero_pk));
        let zero_sig = zero_kp.sign(&catalog_signing_message(&r10b));
        assert_eq!(verify_catalog_signature(&r10b, zero_sig.as_ref(), &[zero_pk, [0u8; 32]]), Err(CatalogError::InvalidSignature));
    }
}
