//! Unified 2-matrix model registry & machine right-sizer across macOS, Windows, Linux, iOS, Android.
//!
//! Enforces the hard invariant `Recommended ⊆ Allowed`, Ed25519 signature verification with
//! monotonic anti-rollback revisions (matching `provider_catalog.rs`), and live disk/RAM/VRAM fit.
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use chrono::{DateTime, Utc};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use crate::models::{GpuBackend, detect_gpu_backend, detect_linux_vram_bytes, detect_system_memory_gib};
use crate::provider_catalog::{CATALOG_SIGNING_PUBKEYS_ED25519, CATALOG_TRUST_GENERATION, compare_catalog_revisions, is_production_accepted_pubkey};
use crate::security_profile::SecurityProfile;
use crate::storage::{make_owner_only_dir, write_owner_only_atomically};
pub const MODEL_MATRIX_SIGN_DOMAIN: &[u8] = b"regents-cloak-model-matrix-v1\n";
pub const DEFAULT_MODEL_MATRIX_BASE_URL: &str = "https://regents.sh/cloak/catalog";
pub const BUNDLED_ALLOWED_MATRIX_JSON: &str = include_str!("../../../../reference/model-matrix-allowed.v1.json");
pub const BUNDLED_RECOMMENDED_MATRIX_JSON: &str = include_str!("../../../../reference/model-matrix-recommended.v1.json");
const MAX_MATRIX_BYTES: usize = 2 * 1024 * 1024;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct MatrixCapabilities {
    pub images: bool, pub tools: bool, pub streaming: bool, pub reasoning_effort: bool, }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct MatrixModelEntry { pub id: String,
    #[serde(default)] pub built_in_model_name: Option<String>,
    pub display_name: String, pub family: String, pub role: String, pub status: String,
    pub platforms: Vec<String>, pub backends: Vec<String>, pub runtime: String, pub format: String,
    pub repo: String, pub revision: String, pub primary_file: String,
    #[serde(default)] pub sha256: Option<String>, pub license: String,
    #[serde(rename = "downloadGB", alias = "downloadGb")] pub download_gb: f64,
    #[serde(rename = "workingMemoryGB", alias = "workingMemoryGb")] pub working_memory_gb: f64,
    #[serde(rename = "minRamGiB", alias = "minRamGib")] pub min_ram_gib: u32,
    #[serde(rename = "minVramGiB", alias = "minVramGib")] pub min_vram_gib: u32,
    #[serde(rename = "minFreeDiskGiB", alias = "minFreeDiskGib")] pub min_free_disk_gib: u32, pub min_chip_tier: u8,
    pub context_tokens: u32, pub capabilities: MatrixCapabilities, pub summary: String, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct MachineTierSpec {
    pub tier_id: String, pub platform: String, pub label: String,
    #[serde(rename = "minRamGiB", alias = "minRamGib")] pub min_ram_gib: u32,
    #[serde(rename = "maxRamGiB", alias = "maxRamGib")] pub max_ram_gib: u32,
    #[serde(rename = "minVramGiB", alias = "minVramGib")] pub min_vram_gib: u32,
    pub backends: Vec<String>, pub min_chip_tier: u8, pub allowed_model_ids: Vec<String>, }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct AllowedModelMatrix {
    pub schema_version: u32, pub matrix_kind: String, pub matrix_revision: String, pub generated_at: String, pub expires_at: String,
    pub models: Vec<MatrixModelEntry>, pub machine_tiers: Vec<MachineTierSpec>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct RecommendedTierEntry {
    pub tier_id: String, pub platform: String, pub default_model_id: String, pub by_role: HashMap<String, String>, pub guidance: String, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct RecommendedModelMatrix {
    pub schema_version: u32, pub matrix_kind: String, pub matrix_revision: String,
    pub allowed_matrix_revision: String, pub generated_at: String, pub expires_at: String, pub tiers: Vec<RecommendedTierEntry>, }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct MachineSpecQuery {
    pub platform: String, pub ram_gib: u32,
    #[serde(default)] pub vram_gib: Option<u32>,
    #[serde(default)] pub backend: Option<String>,
    #[serde(default)] pub chip_tier: u8,
    #[serde(default)] pub free_disk_gib: Option<u32>, }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct EvaluatedMatrixModel {
    pub model: MatrixModelEntry, pub recommended: bool, pub recommended_roles: Vec<String>,
    pub fits_ram: bool, pub fits_vram: bool, pub fits_disk: bool, pub fit_note: String, }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")] pub struct MachineMatrixResolution {
    pub matrix_revision: String, pub matched_tier_id: String, pub matched_tier_label: String, pub platform: String, pub guidance: String,
    pub default_model_id: Option<String>, pub recommended_by_role: HashMap<String, String>,
    pub recommended_models: Vec<EvaluatedMatrixModel>, pub allowed_models: Vec<EvaluatedMatrixModel>, pub disk_constrained_ids: Vec<String>,
}
pub fn current_platform_name() -> &'static str {
    #[cfg(target_os = "macos")] { "macos" }
    #[cfg(windows)] { "windows" }
    #[cfg(target_os = "linux")] { "linux" }
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))] { "linux" } }
pub fn backend_wire_name(b: GpuBackend) -> &'static str { match b { GpuBackend::Metal => "metal", GpuBackend::Cuda => "cuda",
        GpuBackend::Rocm => "rocm", GpuBackend::Vulkan => "vulkan", GpuBackend::CpuAvx2 | GpuBackend::CpuArm64 => "cpu", } }
pub fn detect_host_machine_spec(free_disk_bytes: Option<u64>, chip_tier: u8) -> MachineSpecQuery {
    let ram_gib = detect_system_memory_gib().unwrap_or(16).min(u32::MAX as u64) as u32;
    let vram_gib = detect_linux_vram_bytes().map(|b| (b / (1024 * 1024 * 1024)) as u32); MachineSpecQuery {
        platform: current_platform_name().into(), ram_gib, vram_gib, backend: Some(backend_wire_name(detect_gpu_backend()).into()),
        chip_tier, free_disk_gib: free_disk_bytes.map(|b| (b / 1_000_000_000) as u32), } }
pub fn validate_matrix_pair(allowed: &AllowedModelMatrix, recommended: &RecommendedModelMatrix) -> Result<(), String> {
    if allowed.schema_version != 1 || recommended.schema_version != 1 { return Err("unsupported matrix schemaVersion".into()); }
    let models: HashMap<&str, &MatrixModelEntry> = allowed.models.iter().map(|m| (m.id.as_str(), m)).collect();
    let tiers: HashMap<&str, &MachineTierSpec> = allowed.machine_tiers.iter().map(|t| (t.tier_id.as_str(), t)).collect();
    for rt in &recommended.tiers {
        let Some(at) = tiers.get(rt.tier_id.as_str()) else { return Err(format!("unknown recommended tier '{}'", rt.tier_id)); };
        let allow_set: HashSet<&str> = at.allowed_model_ids.iter().map(String::as_str).collect();
        for mid in std::iter::once(rt.default_model_id.as_str()).chain(rt.by_role.values().map(String::as_str)) {
            if !allow_set.contains(mid) { return Err(format!("subset violation: '{}' not allowed in '{}'", mid, rt.tier_id)); }
            let Some(m) = models.get(mid) else { return Err(format!("unknown model '{mid}'")); };
            if !m.platforms.iter().any(|p| p == &at.platform) { return Err(format!("platform mismatch for '{mid}' in '{}'", rt.tier_id)); }
        } }
    Ok(()) }
pub fn verify_signed_matrix_bytes<T: for<'de> Deserialize<'de>>(canonical_json: &[u8], sig_b64_or_raw: &[u8], pubkeys: &[[u8; 32]; 2],
) -> Result<T, String> { if canonical_json.len() > MAX_MATRIX_BYTES { return Err("matrix exceeds size limit".into()); }
    let sig = if sig_b64_or_raw.len() == 64 { sig_b64_or_raw.to_vec() } else {
        let s = std::str::from_utf8(sig_b64_or_raw).map_err(|_| "invalid sig utf8")?.trim();
        B64.decode(s).map_err(|_| "invalid base64 signature")?
    };
    if sig.len() != 64 { return Err("invalid signature length".into()); }
    let msg = [MODEL_MATRIX_SIGN_DOMAIN, canonical_json].concat();
    let ok = pubkeys.iter().any(|pk| is_production_accepted_pubkey(pk) && UnparsedPublicKey::new(&ED25519, pk).verify(&msg, &sig).is_ok());
    if !ok { return Err("Ed25519 matrix signature verification failed".into()); }
    serde_json::from_slice(canonical_json).map_err(|e| format!("invalid matrix JSON: {e}")) }
fn check_matrix_freshness(expires_at: &str, now: DateTime<Utc>) -> Result<(), String> {
    let exp = DateTime::parse_from_rfc3339(expires_at.trim())
        .map_err(|_| format!("invalid matrix expiresAt timestamp '{expires_at}'"))?
        .with_timezone(&Utc);
    if exp <= now { return Err(format!("model matrix expired at '{expires_at}'")); }
    Ok(())
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredModelMatrixBundle {
    #[serde(default)] trust_generation: u32,
    #[serde(default)] min_revision: Option<String>,
    allowed_b64: String,
    allowed_sig_b64: String,
    recommended_b64: String,
    recommended_sig_b64: String,
}
pub struct ModelMatrixStore { dir: PathBuf, pubkeys: [[u8; 32]; 2] }
impl ModelMatrixStore {
    pub fn new(data_dir: &Path) -> Self { Self { dir: data_dir.join("catalog"), pubkeys: CATALOG_SIGNING_PUBKEYS_ED25519 } }
    pub fn with_pubkeys(data_dir: &Path, pubkeys: [[u8; 32]; 2]) -> Self { Self { dir: data_dir.join("catalog"), pubkeys } }
    fn bundle_path(&self) -> PathBuf { self.dir.join("model-matrix.v1.bundle.json") }
    fn min_revision_path(&self) -> PathBuf { self.dir.join("model-matrix.gen2.min-revision") }
    fn stored_min_revision(&self) -> Option<String> {
        let from_floor = fs::read_to_string(self.min_revision_path()).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let from_bundle = fs::read(self.bundle_path()).ok()
            .and_then(|b| serde_json::from_slice::<StoredModelMatrixBundle>(&b).ok())
            .filter(|b| b.trust_generation >= CATALOG_TRUST_GENERATION)
            .and_then(|b| b.min_revision)
            .filter(|s| !s.trim().is_empty());
        match (from_floor, from_bundle) {
            (Some(a), Some(b)) => Some(if compare_catalog_revisions(&a, &b) == Ordering::Greater { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
    fn effective_min_revision(&self, current_rev: &str) -> String {
        match self.stored_min_revision() {
            Some(saved) if compare_catalog_revisions(&saved, current_rev) == Ordering::Greater => saved,
            _ => current_rev.to_string(),
        }
    }
    pub fn bundled() -> (AllowedModelMatrix, RecommendedModelMatrix) {
        let a: AllowedModelMatrix = serde_json::from_str(BUNDLED_ALLOWED_MATRIX_JSON).expect("bundled allowed matrix valid");
        let r: RecommendedModelMatrix = serde_json::from_str(BUNDLED_RECOMMENDED_MATRIX_JSON).expect("bundled recommended matrix valid");
        (a, r) }
    /// Loads verified matrix pair from the single atomic generation-2 bundle, enforcing numeric
    /// revision comparison, freshness, pair invariants, and the durable anti-rollback floor (`TR-04`).
    pub fn load_verified(&self) -> (AllowedModelMatrix, RecommendedModelMatrix) { self.load_verified_at(Utc::now()) }
    pub fn load_verified_at(&self, now: DateTime<Utc>) -> (AllowedModelMatrix, RecommendedModelMatrix) {
        let bundled = Self::bundled();
        let saved_floor = self.stored_min_revision();
        if let Ok(raw) = fs::read(self.bundle_path())
            && let Ok(bundle) = serde_json::from_slice::<StoredModelMatrixBundle>(&raw)
            && bundle.trust_generation >= CATALOG_TRUST_GENERATION
            && let (Ok(ab), Ok(asb), Ok(rb), Ok(rsb)) = (
                B64.decode(bundle.allowed_b64.trim()), B64.decode(bundle.allowed_sig_b64.trim()),
                B64.decode(bundle.recommended_b64.trim()), B64.decode(bundle.recommended_sig_b64.trim()),
            )
            && let (Ok(a), Ok(r)) = (
                verify_signed_matrix_bytes::<AllowedModelMatrix>(&ab, &asb, &self.pubkeys),
                verify_signed_matrix_bytes::<RecommendedModelMatrix>(&rb, &rsb, &self.pubkeys),
            )
            && check_matrix_freshness(&a.expires_at, now).is_ok()
            && check_matrix_freshness(&r.expires_at, now).is_ok()
            && compare_catalog_revisions(&a.matrix_revision, &bundled.0.matrix_revision) == Ordering::Greater
            && saved_floor.as_deref().is_none_or(|f| compare_catalog_revisions(&a.matrix_revision, f) != Ordering::Less)
            && r.matrix_revision == a.matrix_revision
            && validate_matrix_pair(&a, &r).is_ok()
        { return (a, r); }
        bundled }
    pub fn verify_and_store(&self, allowed_json: &[u8], allowed_sig: &[u8], rec_json: &[u8], rec_sig: &[u8],
    ) -> Result<(AllowedModelMatrix, RecommendedModelMatrix), String> { self.verify_and_store_at(allowed_json, allowed_sig, rec_json, rec_sig, Utc::now()) }
    pub fn verify_and_store_at(&self, allowed_json: &[u8], allowed_sig: &[u8], rec_json: &[u8], rec_sig: &[u8], now: DateTime<Utc>,
    ) -> Result<(AllowedModelMatrix, RecommendedModelMatrix), String> {
        self.refresh_at(allowed_json, allowed_sig, rec_json, rec_sig, now)?
            .ok_or_else(|| "matrix rollback rejected: revision already installed".into())
    }
    fn refresh_at(&self, allowed_json: &[u8], allowed_sig: &[u8], rec_json: &[u8], rec_sig: &[u8], now: DateTime<Utc>,
    ) -> Result<Option<(AllowedModelMatrix, RecommendedModelMatrix)>, String> {
        let (cur_a, cur_r) = self.load_verified_at(now);
        let floor = self.effective_min_revision(&cur_a.matrix_revision);
        let a: AllowedModelMatrix = verify_signed_matrix_bytes(allowed_json, allowed_sig, &self.pubkeys)?;
        let r: RecommendedModelMatrix = verify_signed_matrix_bytes(rec_json, rec_sig, &self.pubkeys)?;
        check_matrix_freshness(&a.expires_at, now)?;
        check_matrix_freshness(&r.expires_at, now)?;
        if a.matrix_revision != r.matrix_revision { return Err("allowed/recommended matrixRevision mismatch".into()); }
        // A verified, identical pair is a completed check, never a write or a lower revision.
        if a.matrix_revision == floor && a == cur_a && r == cur_r { return Ok(None); }
        if compare_catalog_revisions(&a.matrix_revision, &floor) != Ordering::Greater {
            return Err(format!("matrix rollback rejected: '{}' <= '{}'", a.matrix_revision, floor)); }
        validate_matrix_pair(&a, &r)?; make_owner_only_dir(&self.dir).map_err(|e| e.to_string())?;
        let bundle = StoredModelMatrixBundle {
            trust_generation: CATALOG_TRUST_GENERATION,
            min_revision: Some(a.matrix_revision.clone()),
            allowed_b64: B64.encode(allowed_json),
            allowed_sig_b64: B64.encode(allowed_sig),
            recommended_b64: B64.encode(rec_json),
            recommended_sig_b64: B64.encode(rec_sig),
        };
        let bundle_bytes = serde_json::to_vec(&bundle).map_err(|e| e.to_string())?;
        write_owner_only_atomically(&self.bundle_path(), &bundle_bytes).map_err(|e| e.to_string())?;
        write_owner_only_atomically(&self.min_revision_path(), a.matrix_revision.as_bytes()).map_err(|e| e.to_string())?;
        Ok(Some((a, r))) } }
pub fn resolve_machine_model_matrix(allowed: &AllowedModelMatrix, recommended: &RecommendedModelMatrix, query: &MachineSpecQuery,
) -> MachineMatrixResolution { let plat = query.platform.trim().to_ascii_lowercase();
    let backend = query.backend.as_deref().unwrap_or(if plat == "macos" || plat == "ios" { "metal" } else if plat == "android" { "litert" } else { "cpu" }).to_ascii_lowercase();
    let eff_vram = if plat == "macos" || plat == "ios" { ((query.ram_gib as f64) * 0.75) as u32 } else { query.vram_gib.unwrap_or(0) };
    let plat_tiers: Vec<&MachineTierSpec> = allowed.machine_tiers.iter().filter(|t| t.platform == plat).collect();
    let matched_tier = plat_tiers.iter().copied()
        .filter(|t| query.ram_gib >= t.min_ram_gib && query.ram_gib <= t.max_ram_gib && eff_vram >= t.min_vram_gib && query.chip_tier >= t.min_chip_tier && t.backends.iter().any(|b| b == &backend))
        .max_by_key(|t| (t.min_vram_gib, t.min_chip_tier, t.min_ram_gib))
        .or_else(|| plat_tiers.iter().copied().filter(|t| query.ram_gib >= t.min_ram_gib && eff_vram >= t.min_vram_gib).max_by_key(|t| (t.min_vram_gib, t.min_ram_gib)))
        .or_else(|| plat_tiers.first().copied()).unwrap_or(&allowed.machine_tiers[0]);
    let rec_tier = recommended.tiers.iter().find(|t| t.tier_id == matched_tier.tier_id);
    let model_map: HashMap<&str, &MatrixModelEntry> = allowed.models.iter().map(|m| (m.id.as_str(), m)).collect();
    let mut roles_for_model: HashMap<&str, Vec<String>> = HashMap::new();
    if let Some(rt) = rec_tier { for (role, mid) in &rt.by_role { roles_for_model.entry(mid.as_str()).or_default().push(role.clone()); } }
    let mut allowed_models = Vec::new(); let mut recommended_models = Vec::new(); let mut disk_constrained_ids = Vec::new();
    for mid in &matched_tier.allowed_model_ids { let Some(&m) = model_map.get(mid.as_str()) else { continue };
        let fits_ram = query.ram_gib >= m.min_ram_gib; let fits_vram = m.min_vram_gib == 0 || eff_vram >= m.min_vram_gib;
        let fits_disk = query.free_disk_gib.is_none_or(|d| d >= m.min_free_disk_gib);
        if !fits_disk { disk_constrained_ids.push(m.id.clone()); }
        let mut r_roles = roles_for_model.get(m.id.as_str()).cloned().unwrap_or_default(); r_roles.sort();
        let is_rec = rec_tier.is_some_and(|rt| rt.default_model_id == m.id) || !r_roles.is_empty();
        let fit_note = if !fits_ram { format!("Needs {} GB RAM", m.min_ram_gib) }
            else if !fits_vram { format!("Needs {} GB VRAM", m.min_vram_gib) }
            else if !fits_disk { format!("Needs {} GB free disk ({} GB free)", m.min_free_disk_gib, query.free_disk_gib.unwrap_or(0)) }
            else { format!("{:.1} GB · ~{:.1} GB RAM", m.download_gb, m.working_memory_gb) };
        let ev = EvaluatedMatrixModel { model: m.clone(), recommended: is_rec, recommended_roles: r_roles, fits_ram, fits_vram, fits_disk, fit_note };
        if is_rec { recommended_models.push(ev.clone()); }
        allowed_models.push(ev); }
    let mut recommended_by_role = HashMap::new();
    if let Some(rt) = rec_tier { for (role, mid) in &rt.by_role {
            let fits_now = allowed_models.iter().any(|e| e.model.id == *mid && e.fits_ram && e.fits_vram && e.fits_disk);
            if fits_now { recommended_by_role.insert(role.clone(), mid.clone());
            } else if let Some(fb) = allowed_models.iter().rev().find(|e| e.fits_ram && e.fits_vram && e.fits_disk && e.model.role == *role)
                .or_else(|| allowed_models.iter().rev().find(|e| e.fits_ram && e.fits_vram && e.fits_disk))
            { recommended_by_role.insert(role.clone(), fb.model.id.clone()); } else { recommended_by_role.insert(role.clone(), mid.clone());
            } } }
    let default_model_id = rec_tier.map(|rt| {
        if allowed_models.iter().any(|e| e.model.id == rt.default_model_id && e.fits_ram && e.fits_vram && e.fits_disk) {
            rt.default_model_id.clone() } else {
            allowed_models.iter().rev().find(|e| e.fits_ram && e.fits_vram && e.fits_disk).map(|e| e.model.id.clone()).unwrap_or_else(|| rt.default_model_id.clone())
        } });
    MachineMatrixResolution { matrix_revision: allowed.matrix_revision.clone(), matched_tier_id: matched_tier.tier_id.clone(),
        matched_tier_label: matched_tier.label.clone(), platform: plat, guidance: rec_tier.map(|r| r.guidance.clone()).unwrap_or_default(),
        default_model_id, recommended_by_role, recommended_models, allowed_models, disk_constrained_ids, } }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ModelMatrixRefreshResult { pub status: String, pub matrix_revision: String, pub added_model_ids: Vec<String>, pub resolution: MachineMatrixResolution }
pub async fn refresh_model_matrix_ota(store: &ModelMatrixStore, profile: SecurityProfile, offline_session: bool, query: &MachineSpecQuery, known_model_ids: &[String], base_url: Option<&str>) -> ModelMatrixRefreshResult {
    let offline = !matches!(profile, SecurityProfile::PrivateCloud) || offline_session;
    let mut status = if offline { "offline" } else { "unavailable" };
    if !offline && let Ok(client) = reqwest::Client::builder().connect_timeout(Duration::from_secs(4)).timeout(Duration::from_secs(6)).user_agent("regents-cloak/0.10").build() {
        let base = base_url.unwrap_or(DEFAULT_MODEL_MATRIX_BASE_URL).trim_end_matches('/');
        let fetch = |name: &str| { let c = client.clone(); let u = format!("{base}/{name}"); async move {
            let r = c.get(&u).send().await.ok()?; if !r.status().is_success() { return None; }
            let b = r.bytes().await.ok()?; (b.len() <= MAX_MATRIX_BYTES).then(|| b.to_vec()) } };
        let (ab, asb, rb, rsb) = tokio::join!(fetch("model-matrix-allowed.v1.json"), fetch("model-matrix-allowed.v1.sig"), fetch("model-matrix-recommended.v1.json"), fetch("model-matrix-recommended.v1.sig"));
        if let (Some(a), Some(asig), Some(r), Some(rsig)) = (ab, asb, rb, rsb)
            && let Ok(change) = store.refresh_at(&a, &asig, &r, &rsig, Utc::now()) {
            status = if change.is_some() { "updated" } else { "upToDate" };
        }
    }
    let (allowed, recommended) = store.load_verified();
    let res = resolve_machine_model_matrix(&allowed, &recommended, query);
    let known: HashSet<&str> = known_model_ids.iter().map(String::as_str).collect();
    let added: Vec<String> = res.allowed_models.iter().filter(|m| m.fits_ram && m.fits_vram && !known.contains(m.model.id.as_str()) && m.model.built_in_model_name.as_deref().is_none_or(|b| !known.contains(b))).map(|m| m.model.id.clone()).collect();
    ModelMatrixRefreshResult { status: status.into(), matrix_revision: res.matrix_revision.clone(), added_model_ids: added, resolution: res } }
#[cfg(test)]
mod tests { use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    #[test] fn bundled_matrices_satisfy_subset_and_disk_aware_right_sizing() { let (a, r) = ModelMatrixStore::bundled();
        validate_matrix_pair(&a, &r).expect("bundled matrices valid");
        let mac64_low_disk = resolve_machine_model_matrix(&a, &r, &MachineSpecQuery {
            platform: "macos".into(), ram_gib: 64, vram_gib: None, backend: Some("metal".into()), chip_tier: 2, free_disk_gib: Some(20), });
        assert_eq!(mac64_low_disk.matched_tier_id, "macos-64gb");
        assert!(mac64_low_disk.disk_constrained_ids.contains(&"qwen38-flash-next-jang2l".to_string()));
        assert_ne!(mac64_low_disk.recommended_by_role.get("codingTools").map(String::as_str), Some("qwen38-flash-next-jang2l"));
        let win24 = resolve_machine_model_matrix(&a, &r, &MachineSpecQuery {
            platform: "windows".into(), ram_gib: 32, vram_gib: Some(24), backend: Some("cuda".into()), chip_tier: 0, free_disk_gib: Some(200),
        }); assert_eq!(win24.matched_tier_id, "windows-gpu-24gb"); assert!(win24.allowed_models.iter().all(|m| m.model.format != "mlx"));
        assert_eq!(win24.default_model_id.as_deref(), Some("inkling-mini-nvfp4-gguf"));
        let ios8 = resolve_machine_model_matrix(&a, &r, &MachineSpecQuery {
            platform: "ios".into(), ram_gib: 8, vram_gib: None, backend: Some("metal".into()), chip_tier: 0, free_disk_gib: Some(30), });
        assert_eq!(ios8.default_model_id.as_deref(), Some("inkling-mini-ios-lookatmyquant"));
        let and8 = resolve_machine_model_matrix(&a, &r, &MachineSpecQuery {
            platform: "android".into(), ram_gib: 8, vram_gib: None, backend: Some("litert".into()), chip_tier: 0, free_disk_gib: Some(20),
        }); assert_eq!(and8.default_model_id.as_deref(), Some("gemma-3-4b-litert-q4")); }
    #[test] fn signed_matrix_store_enforces_ed25519_and_anti_rollback() { let tmp = tempfile::tempdir().unwrap();
        let kp = Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap(); let mut pk = [0u8; 32];
        pk.copy_from_slice(kp.public_key().as_ref()); let store = ModelMatrixStore::with_pubkeys(tmp.path(), [pk, [0u8; 32]]);
        let (mut a, mut r) = ModelMatrixStore::bundled(); a.matrix_revision = "2026-12-10.02".into();
        r.matrix_revision = "2026-12-10.02".into(); r.allowed_matrix_revision = "2026-12-10.02".into();
        let (ab, rb) = (serde_json::to_vec(&a).unwrap(), serde_json::to_vec(&r).unwrap());
        let sig_a = kp.sign(&[MODEL_MATRIX_SIGN_DOMAIN, &ab].concat()); let sig_r = kp.sign(&[MODEL_MATRIX_SIGN_DOMAIN, &rb].concat());
        let (la, _) = store.verify_and_store(&ab, sig_a.as_ref(), &rb, sig_r.as_ref()).expect("valid signed update");
        assert_eq!(la.matrix_revision, "2026-12-10.02");
        assert!(store.verify_and_store(&ab, sig_a.as_ref(), &rb, sig_r.as_ref()).is_err(), "replay/rollback must fail");
        // Numeric revision ordering: .10 > .02, AND expiry enforcement, AND retired zero-seed key rejection.
        let (mut a10, mut r10) = ModelMatrixStore::bundled();
        a10.matrix_revision = "2026-12-10.10".into(); r10.matrix_revision = "2026-12-10.10".into(); r10.allowed_matrix_revision = "2026-12-10.10".into();
        let (a10b, r10b) = (serde_json::to_vec(&a10).unwrap(), serde_json::to_vec(&r10).unwrap());
        let (sa10, sr10) = (kp.sign(&[MODEL_MATRIX_SIGN_DOMAIN, &a10b].concat()), kp.sign(&[MODEL_MATRIX_SIGN_DOMAIN, &r10b].concat()));
        assert_eq!(store.verify_and_store(&a10b, sa10.as_ref(), &r10b, sr10.as_ref()).unwrap().0.matrix_revision, "2026-12-10.10");
        assert_eq!(store.load_verified().0.matrix_revision, "2026-12-10.10");
        // Expired matrix rejected even with valid signature.
        let (mut aex, mut rex) = ModelMatrixStore::bundled();
        aex.matrix_revision = "2026-12-10.11".into(); aex.expires_at = "2020-01-01T00:00:00Z".into();
        rex.matrix_revision = "2026-12-10.11".into(); rex.allowed_matrix_revision = "2026-12-10.11".into();
        let (aexb, rexb) = (serde_json::to_vec(&aex).unwrap(), serde_json::to_vec(&rex).unwrap());
        let (saex, srex) = (kp.sign(&[MODEL_MATRIX_SIGN_DOMAIN, &aexb].concat()), kp.sign(&[MODEL_MATRIX_SIGN_DOMAIN, &rexb].concat()));
        assert!(store.verify_and_store(&aexb, saex.as_ref(), &rexb, srex.as_ref()).is_err(), "expired matrix must fail");
        // Deleting atomic bundle still preserves durable floor against rollback.
        fs::remove_file(store.bundle_path()).unwrap();
        assert!(store.verify_and_store(&ab, sig_a.as_ref(), &rb, sig_r.as_ref()).is_err(), "durable floor must block rollback after bundle delete");
        // Retired zero-seed pubkey rejected unconditionally.
        let zkp = Ed25519KeyPair::from_seed_unchecked(&[0u8; 32]).unwrap();
        let mut zpk = [0u8; 32]; zpk.copy_from_slice(zkp.public_key().as_ref());
        let zsig = zkp.sign(&[MODEL_MATRIX_SIGN_DOMAIN, &a10b].concat());
        assert!(verify_signed_matrix_bytes::<AllowedModelMatrix>(&a10b, zsig.as_ref(), &[zpk, [0u8; 32]]).is_err()); }
    #[tokio::test] async fn refresh_model_matrix_ota_gates_offline_and_detects_new_models() {
        let tmp = tempfile::tempdir().unwrap(); let store = ModelMatrixStore::new(tmp.path());
        let q = MachineSpecQuery { platform: "macos".into(), ram_gib: 48, vram_gib: None, backend: Some("metal".into()), chip_tier: 2, free_disk_gib: Some(200) };
        let base_ids: Vec<String> = resolve_machine_model_matrix(&ModelMatrixStore::bundled().0, &ModelMatrixStore::bundled().1, &q).allowed_models.into_iter().map(|m| m.model.id).collect();
        assert!(base_ids.contains(&"qwen4-35b-a3b-ud-q3".to_string()));
        let off = refresh_model_matrix_ota(&store, SecurityProfile::LocalOnly, false, &q, &base_ids, Some("http://127.0.0.1:1")).await;
        assert_eq!(off.status, "offline"); assert!(off.added_model_ids.is_empty());
        let without_qwen4: Vec<String> = base_ids.iter().filter(|id| *id != "qwen4-35b-a3b-ud-q3").cloned().collect();
        let diff = refresh_model_matrix_ota(&store, SecurityProfile::PrivateCloud, true, &q, &without_qwen4, None).await;
        assert_eq!(diff.status, "offline"); assert_eq!(diff.added_model_ids, vec!["qwen4-35b-a3b-ud-q3"]); } }
