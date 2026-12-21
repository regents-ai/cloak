//! Wave 3 — Sovereign Compute & Compounding Flywheel:
//! - Pillar 3A: Closed-Loop Specialist LoRA Flywheel (category readiness detector, scrubbed dataset + Apple Silicon RAM fit prep, fail-closed A/B evaluation promotion, instant base rollback, and promoted-adapter priority in Taskmarket model recommendations).
//! - Pillar 3B: Unified 4-Tier Local Compute Arbiter + `cloak-auto-economy` Difficulty-Aware Local-First Escalation classifier (strictly respects `LocalOnly`, `offline_enforced`, exact-target capability evidence, and `TaskMarginBudget`).
//! - Pillar 3C: Cross-Harness Shared Anti-Basin Dead-End Memory Bus + Zero-Trust Read-Only 24/7 Cloud Scout Watchlist alerts (`cloak_tm_notify_match`).

use crate::local_ai_power::{
    AppleSiliconLoraPlan, DataRecipeBuildReport, DataRecipeFormat, DataRecipeRequest,
    RecipeConversationInput, RecipeTurnInput, build_training_dataset,
    estimate_apple_silicon_lora_plan,
};
use crate::local_ai_wave2::{
    LoraJobStore, LoraPromotionDecision, LoraTrainingJob, LoraTrainingJobSpec,
    evaluate_lora_promotion,
};
use crate::local_models_studio::{PinnedArtifactStore, is_apple_silicon_host};
use crate::memory_governor::MemoryPressureLevel;
use crate::privacy_shield::PrivacyShield;
use crate::security_profile::SecurityProfile;
use crate::storage;
use crate::taskmarket::{
    ModelRecommendation, RichTaskDetail, TaskPlaybookEntry, TaskmarketError,
    recommend_model_for_task_with_pins,
};
use crate::taskmarket_tempo::with_taskmarket_lock;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use uuid::Uuid;

pub const DEFAULT_LORA_FLYWHEEL_THRESHOLD: usize = 5;
pub const ECONOMY_AUTO_MODEL_ID: &str = "cloak-auto-economy";
const MAX_DEAD_ENDS: usize = 250;
const MAX_SCOUT_ALERTS: usize = 50;
const SCOUT_DEDUPE_SECS: i64 = 900;

fn default_min_idle_yield_secs() -> u64 { 180 }

// ---- Pillar 3A: Closed-Loop Specialist LoRA Flywheel ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct PromotedCategoryAdapter {
    pub category: String,
    pub base_model_id: String,
    pub adapter_id: String,
    #[serde(default)] pub adapter_path: Option<String>,
    #[serde(default)] pub dataset_sha256: Option<String>,
    pub base_pass_pct: f64,
    pub adapter_pass_pct: f64,
    pub base_tps: f64,
    pub adapter_tps: f64,
    pub quality_delta_pct: f64,
    pub speed_ratio: f64,
    pub promoted_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct LoraFlywheelCandidate {
    pub category: String,
    pub accepted_count: usize,
    pub avg_rating: f64,
    pub avg_net_profit_micro_usd: i64,
    pub top_base_model: String,
    pub ready_to_train: bool,
    pub threshold: usize,
    pub promoted_adapter: Option<PromotedCategoryAdapter>,
    pub headline: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct LoraFlywheelPrepReport {
    pub category: String,
    pub base_model_id: String,
    pub dataset: DataRecipeBuildReport,
    pub ram_plan: AppleSiliconLoraPlan,
    pub lora_job: LoraTrainingJob,
    pub apple_silicon_host: bool,
    pub honest_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct PromoteAdapterRequest {
    pub category: String,
    pub base_model_id: String,
    pub adapter_id: String,
    #[serde(default)] pub adapter_path: Option<String>,
    #[serde(default)] pub dataset_sha256: Option<String>,
    pub base_pass_pct: f64,
    pub adapter_pass_pct: f64,
    pub base_tps: f64,
    pub adapter_tps: f64,
}

fn load_tm_json<T: DeserializeOwned + Default>(tm_dir: &Path, file: &str) -> T {
    storage::read_json_opt(&tm_dir.join(file)).unwrap_or_default()
}

fn update_tm_json_locked<T: Serialize + DeserializeOwned + Default, R>(
    tm_dir: &Path,
    file: &str,
    mutate: impl FnOnce(&mut T) -> Result<(R, bool), TaskmarketError>,
) -> Result<R, TaskmarketError> {
    with_taskmarket_lock(tm_dir, || {
        let path = tm_dir.join(file);
        let mut data: T = storage::read_json_opt(&path).unwrap_or_default();
        let (out, dirty) = mutate(&mut data)?;
        if dirty {
            storage::write_json_pretty_atomically(&path, &data)
                .map_err(|e| TaskmarketError::JournalPersistenceFailed(format!("write {file}: {e}")))?;
        }
        Ok(out)
    })
}

fn scrub_and_truncate(raw: &str, max_chars: usize) -> String {
    PrivacyShield::scrub_secrets(raw.trim()).0.chars().take(max_chars).collect()
}

pub fn load_promoted_adapters(tm_dir: &Path) -> BTreeMap<String, PromotedCategoryAdapter> {
    load_tm_json(tm_dir, "promoted_adapters.json")
}

pub fn detect_lora_flywheel_candidates(
    playbook: &[TaskPlaybookEntry],
    promoted: &BTreeMap<String, PromotedCategoryAdapter>,
    min_accepted: usize,
) -> Vec<LoraFlywheelCandidate> {
    let threshold = min_accepted.max(1);
    #[derive(Default)]
    struct CatAgg { count: usize, noted_count: usize, rating_sum: u64, profit_sum: i64, models: BTreeMap<String, usize> }
    let mut by_cat: BTreeMap<String, CatAgg> = BTreeMap::new();
    for entry in playbook {
        if !entry.accepted { continue; }
        let cat = entry.category.trim().to_ascii_lowercase();
        if cat.is_empty() { continue; }
        let a = by_cat.entry(cat).or_default();
        a.count += 1;
        if !entry.winning_notes.trim().is_empty() { a.noted_count += 1; }
        a.rating_sum += u64::from(entry.rating);
        a.profit_sum = a.profit_sum.saturating_add(entry.true_net_profit_micro_usd);
        *a.models.entry(entry.model_id.clone()).or_insert(0) += 1;
    }
    let mut out: Vec<LoraFlywheelCandidate> = by_cat.into_iter().map(|(category, a)| {
        let top_base_model = a.models.into_iter().max_by_key(|(_, n)| *n).map(|(m, _)| m).unwrap_or_else(|| "inkling-mini-ora-2.6bpw".into());
        let avg_rating = a.rating_sum as f64 / a.count.max(1) as f64;
        let avg_net_profit_micro_usd = a.profit_sum / a.count.max(1) as i64;
        let ready_to_train = a.count >= threshold && a.noted_count > 0;
        let promoted_adapter = promoted.get(&category).cloned();
        let headline = if let Some(ref pa) = promoted_adapter {
            format!("Specialist LoRA `{}` active on `{}` ({:+.1}% holdout, {} accepted wins)", pa.adapter_id, pa.base_model_id, pa.quality_delta_pct, a.count)
        } else if ready_to_train {
            format!("{} accepted `{}` wins ({} with notes) — ready to build a $0 local specialist LoRA!", a.count, category, a.noted_count)
        } else if a.count >= threshold {
            format!("{} accepted `{}` wins, but 0 have winning notes — add winning notes to build a LoRA dataset.", a.count, category)
        } else {
            format!("{}/{} accepted `{}` wins toward specialist LoRA threshold.", a.count, threshold, category)
        };
        LoraFlywheelCandidate { category, accepted_count: a.count, avg_rating, avg_net_profit_micro_usd, top_base_model, ready_to_train, threshold, promoted_adapter, headline }
    }).collect();
    out.sort_by(|a, b| b.ready_to_train.cmp(&a.ready_to_train).then_with(|| b.accepted_count.cmp(&a.accepted_count)).then_with(|| a.category.cmp(&b.category)));
    out
}

#[allow(clippy::too_many_arguments)]
pub fn prepare_category_lora_flywheel(
    data_dir: &Path,
    tm_dir: &Path,
    playbook: &[TaskPlaybookEntry],
    category: &str,
    base_model_id: Option<&str>,
    model_weight_bytes: u64,
    host_ram_bytes: u64,
    resident_chat_bytes: u64,
    private_words: &[String],
) -> Result<LoraFlywheelPrepReport, TaskmarketError> {
    let cat_norm = category.trim().to_ascii_lowercase();
    if cat_norm.is_empty() { return Err(TaskmarketError::InvalidState("category is required".into())); }
    let matching: Vec<&TaskPlaybookEntry> = playbook.iter().filter(|e| e.accepted && e.category.trim().eq_ignore_ascii_case(&cat_norm) && !e.winning_notes.trim().is_empty()).collect();
    if matching.is_empty() {
        return Err(TaskmarketError::InvalidState(format!("No accepted playbook entries with winning notes found for category '{cat_norm}'.")));
    }
    let resolved_base = base_model_id.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
        .unwrap_or_else(|| matching[0].model_id.clone());
    let safe_cat: String = cat_norm.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' }).take(48).collect();
    let ds_dir = tm_dir.join("lora-datasets").join(&safe_cat);
    let ds_file = ds_dir.join("train.jsonl");
    let adapter_out_dir = tm_dir.join("lora-adapters").join(&safe_cat);
    let conversations: Vec<RecipeConversationInput> = matching.iter().enumerate().map(|(idx, e)| RecipeConversationInput {
        id: format!("tm-win-{}-{}", e.task_id, idx + 1),
        title: format!("Taskmarket {} win ({})", e.category, e.task_id),
        system_prompt: Some(format!("You are a local specialist for `{}` tasks. Produce concise, verified deliverables.", e.category)),
        turns: vec![RecipeTurnInput {
            user: format!("Complete a `{}` task (tags: {}) meeting all structured verification checks.", e.category, e.tags.join(", ")),
            assistant: Some(e.winning_notes.clone()),
            thinking: None,
            rejected_assistant: None,
        }],
    }).collect();
    let req = DataRecipeRequest {
        format: DataRecipeFormat::Chatml,
        conversations,
        source_files: Vec::new(),
        data_dir: None,
        include_taskmarket_playbooks: false,
        scrub_secrets: true,
        mask_pii: true,
        private_words: private_words.to_vec(),
        include_thinking: false,
        host_ram_bytes,
        output_path: Some(ds_file),
    };
    let dataset = build_training_dataset(&req).map_err(TaskmarketError::InvalidState)?;
    let ram_plan = estimate_apple_silicon_lora_plan(model_weight_bytes.max(4 * 1_073_741_824), 4096, host_ram_bytes.max(16 * 1_073_741_824), resident_chat_bytes, 16, 1, 4);
    let job_spec = LoraTrainingJobSpec {
        model_repo_or_path: resolved_base.clone(),
        dataset_dir: ds_dir.to_string_lossy().into_owned(),
        adapter_out_dir: adapter_out_dir.to_string_lossy().into_owned(),
        iters: 200,
        lora_rank: ram_plan.recommended_rank,
        batch_size: ram_plan.recommended_batch_size,
        learning_rate: 1e-4,
        max_seq_length: ram_plan.recommended_max_seq_len,
        resume_adapter_file: None,
        early_stop_patience: 3,
    };
    let lora_job = LoraJobStore::new(data_dir).propose_job(job_spec).map_err(TaskmarketError::JournalPersistenceFailed)?;
    let apple_silicon = is_apple_silicon_host();
    let honest_note = if apple_silicon {
        format!("Scrubbed {} training row(s) (sha256 {}…). Base model stays pinned side-by-side; promote only after holdout A/B evaluation passes.", dataset.row_count, &dataset.dataset_sha256[..12.min(dataset.dataset_sha256.len())])
    } else {
        "Scrubbed JSONL dataset prepared and verified. Local MLX LoRA training requires Apple Silicon; you can export this dataset to your local trainer and evaluate the resulting GGUF/LoRA adapter side-by-side here.".into()
    };
    Ok(LoraFlywheelPrepReport { category: cat_norm, base_model_id: resolved_base, dataset, ram_plan, lora_job, apple_silicon_host: apple_silicon, honest_note })
}

pub fn promote_category_specialist_adapter(
    tm_dir: &Path,
    req: PromoteAdapterRequest,
) -> Result<(LoraPromotionDecision, Option<PromotedCategoryAdapter>), TaskmarketError> {
    let cat = req.category.trim().to_ascii_lowercase();
    if cat.is_empty() || req.base_model_id.trim().is_empty() || req.adapter_id.trim().is_empty() {
        return Err(TaskmarketError::InvalidState("category, baseModelId, and adapterId are required.".into()));
    }
    let decision = evaluate_lora_promotion(req.base_pass_pct, req.adapter_pass_pct, req.base_tps, req.adapter_tps);
    if !decision.promote_recommended {
        return Ok((decision, None));
    }
    let record = PromotedCategoryAdapter {
        category: cat.clone(),
        base_model_id: req.base_model_id.trim().to_string(),
        adapter_id: req.adapter_id.trim().to_string(),
        adapter_path: req.adapter_path.filter(|s| !s.trim().is_empty()),
        dataset_sha256: req.dataset_sha256.filter(|s| !s.trim().is_empty()),
        base_pass_pct: req.base_pass_pct,
        adapter_pass_pct: req.adapter_pass_pct,
        base_tps: req.base_tps,
        adapter_tps: req.adapter_tps,
        quality_delta_pct: decision.quality_delta_pct,
        speed_ratio: decision.speed_ratio,
        promoted_at: Utc::now(),
    };
    update_tm_json_locked(tm_dir, "promoted_adapters.json", |map: &mut BTreeMap<String, PromotedCategoryAdapter>| {
        map.insert(cat, record.clone());
        Ok(((), true))
    })?;
    Ok((decision, Some(record)))
}

pub fn rollback_category_specialist_adapter(tm_dir: &Path, category: &str) -> Result<bool, TaskmarketError> {
    let cat = category.trim().to_ascii_lowercase();
    update_tm_json_locked(tm_dir, "promoted_adapters.json", |map: &mut BTreeMap<String, PromotedCategoryAdapter>| {
        let removed = map.remove(&cat).is_some();
        Ok((removed, removed))
    })
}

/// Recommends a local model for a Taskmarket task, preferring (1) a verified promoted specialist
/// LoRA adapter for the task's category, then (2) a user-pinned verified GGUF/MLX artifact, then
/// (3) Cloak's curated hardware-aware recommendation.
pub fn recommend_model_for_task_with_flywheel(
    task: &RichTaskDetail,
    host_ram_gib: u64,
    installed_models: &[String],
    pin_store: &PinnedArtifactStore,
    tm_dir: &Path,
) -> ModelRecommendation {
    let base = recommend_model_for_task_with_pins(task, host_ram_gib, installed_models, pin_store);
    let promoted = load_promoted_adapters(tm_dir);
    let cat_keys: Vec<String> = std::iter::once(base.category.to_ascii_lowercase())
        .chain(task.summary.category.iter().map(|c| c.trim().to_ascii_lowercase()))
        .chain(task.summary.tags.iter().map(|t| t.trim().to_ascii_lowercase()))
        .collect();
    for key in cat_keys {
        if let Some(pa) = promoted.get(&key) {
            return ModelRecommendation {
                model_id: pa.base_model_id.clone(),
                adapter_id: Some(pa.adapter_id.clone()),
                rationale: format!("Promoted specialist LoRA `{}` on `{}` ({:+.1}% holdout eval, {:.2}x speed, $0 local compute).", pa.adapter_id, pa.base_model_id, pa.quality_delta_pct, pa.speed_ratio),
                estimated_compute_cost_usd: 0.0,
                fits_hardware: true,
                installed: true,
                missing_capability: None,
                ..base
            };
        }
    }
    base
}

// ---- Pillar 3B: Unified 4-Tier Local Compute Arbiter + `cloak-auto-economy` ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum ComputeWorkloadTier {
    Tier0ForegroundHuman = 0,
    Tier1ActivePaidCommitment = 1,
    Tier2IdleYield = 2,
    Tier3BackgroundMaintenance = 3,
}

/// Default conservative upload rate cap for consented discretionary model seeding (1 MiB/s per QOS-01).
pub const DEFAULT_MODEL_SEEDING_UPLOAD_BPS: u64 = 1_048_576;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ComputeArbiterInput {
    pub host_ram_bytes: u64,
    pub free_ram_bytes: u64,
    pub memory_pressure: MemoryPressureLevel,
    #[serde(default)] pub foreground_human_active: bool,
    #[serde(default)] pub active_coding_turns: u32,
    #[serde(default)] pub active_paid_commitments: usize,
    #[serde(default)] pub nearest_commitment_deadline_secs: Option<u64>,
    #[serde(default)] pub darkbloom_serving_active: bool,
    #[serde(default)] pub yukon_sprint_active: bool,
    #[serde(default)] pub on_ac_power: bool,
    #[serde(default)] pub thermal_nominal: bool,
    #[serde(default)] pub user_idle_secs: u64,
    #[serde(default = "default_min_idle_yield_secs")] pub min_idle_secs_for_yield: u64,
    #[serde(default)] pub metered_or_unknown_network: bool,
    #[serde(default)] pub disk_pressure_high: bool,
    #[serde(default)] pub requested_upload_cap_bps: Option<u64>,
    #[serde(default)] pub active_model_install: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ComputeArbiterDecision {
    pub winning_tier: ComputeWorkloadTier,
    pub allow_foreground_chat: bool,
    pub allow_taskmarket_worker: bool,
    pub pause_darkbloom: bool,
    pub pause_yukon: bool,
    pub evict_idle_auxiliaries: bool,
    pub evict_idle_heavy_models: bool,
    /// User-requested model installation (download + verification) admission.
    pub allow_model_transfer: bool,
    /// Explicit discretionary model seeding admission (NEVER inferred from Tier 3 winning!).
    pub allow_model_seeding: bool,
    /// Effective upload cap in bytes/sec (`0` whenever `allow_model_seeding` is `false`).
    pub recommended_upload_bps: u64,
    /// Max concurrent SHA-256 verification workers (`1` under load/pressure, `2` when idle).
    pub verification_io_concurrency: u32,
    /// Explicit human-readable reasons why discretionary model seeding is paused.
    pub seeding_pause_reasons: Vec<String>,
    pub rationale: Vec<String>,
}

pub fn evaluate_compute_arbitration(input: &ComputeArbiterInput) -> ComputeArbiterDecision {
    const SIX_GIB: u64 = 6 * 1_073_741_824;
    let mut rationale = Vec::new();
    let tier0_active = input.foreground_human_active || input.active_coding_turns > 0;
    let tight_ram = input.free_ram_bytes < SIX_GIB || input.memory_pressure != MemoryPressureLevel::Normal;
    let urgent_commitment = input.active_paid_commitments > 0
        && (tight_ram || input.nearest_commitment_deadline_secs.is_some_and(|s| s <= 3_600));
    let critical = input.memory_pressure == MemoryPressureLevel::Critical;

    let mut pause_darkbloom = false;
    let mut pause_yukon = false;
    let mut evict_idle_auxiliaries = false;
    let mut evict_idle_heavy_models = false;

    if critical {
        pause_darkbloom = true;
        pause_yukon = true;
        evict_idle_auxiliaries = true;
        evict_idle_heavy_models = true;
        rationale.push("Critical OS memory pressure — pausing idle yield and evicting all idle models.".into());
    } else if input.memory_pressure == MemoryPressureLevel::Warning {
        pause_darkbloom = true;
        pause_yukon = true;
        evict_idle_auxiliaries = true;
        rationale.push("Warning OS memory pressure — pausing idle yield and evicting idle auxiliaries.".into());
    }

    let winning_tier = if tier0_active {
        pause_darkbloom = true;
        pause_yukon = true;
        if tight_ram { evict_idle_auxiliaries = true; }
        rationale.push("Tier 0 (Foreground Human / Active Coding Agent) holds GPU/RAM priority; idle yield paused.".into());
        ComputeWorkloadTier::Tier0ForegroundHuman
    } else if input.active_paid_commitments > 0 {
        if urgent_commitment {
            pause_darkbloom = true;
            pause_yukon = true;
            rationale.push("Tier 1 (Active Paid Taskmarket Commitment) prioritized — Darkbloom/Yukon paused to protect deadline & RAM headroom.".into());
        } else {
            rationale.push("Tier 1 (Active Paid Taskmarket Commitment) active with comfortable RAM headroom.".into());
        }
        ComputeWorkloadTier::Tier1ActivePaidCommitment
    } else if input.on_ac_power && input.thermal_nominal && input.user_idle_secs >= input.min_idle_secs_for_yield && !tight_ram {
        rationale.push("Tier 2 (Idle Yield: Darkbloom / Yukon) admitted — AC power, thermal nominal, foreground idle, RAM healthy.".into());
        ComputeWorkloadTier::Tier2IdleYield
    } else {
        pause_darkbloom = true;
        pause_yukon = true;
        let mut gates = Vec::new();
        if !input.on_ac_power { gates.push("battery power"); }
        if !input.thermal_nominal { gates.push("elevated thermals"); }
        if input.user_idle_secs < input.min_idle_secs_for_yield { gates.push("recent user activity"); }
        if tight_ram { gates.push("tight free RAM"); }
        rationale.push(format!("Idle yield paused ({}); background maintenance only.", gates.join(", ")));
        ComputeWorkloadTier::Tier3BackgroundMaintenance
    };

    // Explicit discretionary model seeding admission (QOS-01): NEVER infer from Tier 3 winning.
    let mut seeding_pause_reasons = Vec::new();
    if critical || input.memory_pressure == MemoryPressureLevel::Warning { seeding_pause_reasons.push("memory pressure".into()); }
    else if tight_ram { seeding_pause_reasons.push("tight free RAM".into()); }
    if tier0_active { seeding_pause_reasons.push("foreground chat or coding agent active".into()); }
    if urgent_commitment { seeding_pause_reasons.push("urgent paid Taskmarket deadline".into()); }
    if !input.on_ac_power { seeding_pause_reasons.push("running on battery".into()); }
    if !input.thermal_nominal { seeding_pause_reasons.push("elevated thermals".into()); }
    if input.metered_or_unknown_network { seeding_pause_reasons.push("metered or unknown-cost network".into()); }
    if input.disk_pressure_high { seeding_pause_reasons.push("high disk pressure".into()); }
    if input.user_idle_secs < input.min_idle_secs_for_yield { seeding_pause_reasons.push("recent foreground activity".into()); }
    let allow_model_seeding = seeding_pause_reasons.is_empty();
    let allow_model_transfer = !critical && !input.disk_pressure_high;
    let base_cap = input.requested_upload_cap_bps.unwrap_or(DEFAULT_MODEL_SEEDING_UPLOAD_BPS).max(65_536);
    let recommended_upload_bps = if !allow_model_seeding { 0 }
        else if input.active_paid_commitments > 0 || input.active_model_install { (base_cap / 2).max(65_536) }
        else { base_cap };
    let verification_io_concurrency = if tier0_active || urgent_commitment || tight_ram || input.disk_pressure_high { 1 } else { 2 };

    ComputeArbiterDecision {
        winning_tier,
        allow_foreground_chat: true,
        allow_taskmarket_worker: !critical || tier0_active,
        pause_darkbloom,
        pause_yukon,
        evict_idle_auxiliaries,
        evict_idle_heavy_models,
        allow_model_transfer,
        allow_model_seeding,
        recommended_upload_bps,
        verification_io_concurrency,
        seeding_pause_reasons,
        rationale,
    }
}

pub fn is_economy_auto_model(model: &str) -> bool {
    let low = model.trim().to_ascii_lowercase();
    matches!(low.as_str(), "cloak-auto-economy" | "cloak/cloak-auto-economy" | "auto-economy")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum EconomyDecisionKind {
    LocalZeroCost,
    EscalatePrivateCloud,
    LocalFallbackCloudBlocked,
}

impl EconomyDecisionKind {
    pub const fn header_value(self) -> &'static str {
        match self {
            Self::LocalZeroCost => "local",
            Self::EscalatePrivateCloud => "escalated",
            Self::LocalFallbackCloudBlocked => "local-fallback",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct EconomyRouteInput {
    pub security_profile: SecurityProfile,
    #[serde(default)] pub offline_enforced: bool,
    #[serde(default)] pub app_local_only: bool,
    #[serde(default)] pub local_available: bool,
    #[serde(default)] pub cloud_available: bool,
    #[serde(default)] pub local_serving_context: Option<u32>,
    #[serde(default)] pub local_supports_vision: bool,
    #[serde(default)] pub local_supports_tools: bool,
    #[serde(default)] pub requires_images: bool,
    #[serde(default)] pub requires_audio: bool,
    #[serde(default)] pub requires_tools: bool,
    #[serde(default)] pub requires_structured_output: bool,
    #[serde(default)] pub estimated_prompt_tokens: u32,
    #[serde(default)] pub message_count: usize,
    #[serde(default)] pub prior_local_failures: u32,
    #[serde(default)] pub last_user_preview: String,
    #[serde(default = "default_true_flywheel")] pub task_margin_allows_cloud: bool,
    #[serde(default)] pub turn_kind: crate::harness_adapt::TurnKind,
    #[serde(default)] pub pinned_session_route: Option<crate::security_profile::DoorRoute>,
}

fn default_true_flywheel() -> bool { true }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct EconomyRouteDecision {
    pub decision: EconomyDecisionKind,
    pub prefer_local_first: bool,
    pub complexity_score: u8,
    pub reason: String,
}

pub fn classify_economy_turn(input: &EconomyRouteInput) -> EconomyRouteDecision {
    let low = input.last_user_preview.to_ascii_lowercase();
    let mut score: u32 = 10;
    if input.estimated_prompt_tokens >= 6_000 { score += 35; }
    else if input.estimated_prompt_tokens >= 2_500 { score += 18; }
    if input.message_count >= 14 { score += 25; }
    else if input.message_count >= 8 { score += 12; }
    if input.requires_tools { score += 12; }
    if input.requires_images || input.requires_audio { score += 15; }
    const HARD_MARKERS: &[&str] = &[
        "architect", "multi-file", "security audit", "formal proof", "race condition", "deadlock",
        "cryptograph", "distributed consensus", "refactor entire", "root cause", "theorem", "tla+",
    ];
    if HARD_MARKERS.iter().any(|m| low.contains(m)) { score += 30; }
    if input.requires_structured_output {
        score += 10;
    }
    const ROUTINE_MARKERS: &[&str] = &[
        "format", "lint", "rename", "summarize", "json", "csv", "typo", "docstring", "comment",
        "git status", "git diff", "boilerplate", "convert", "extract", "fix test",
    ];
    if ROUTINE_MARKERS.iter().any(|m| low.contains(m)) && input.estimated_prompt_tokens < 2_500 {
        score = score.saturating_sub(15);
    }
    let complexity_score = score.min(100) as u8;

    let cloud_permitted = input.security_profile != SecurityProfile::LocalOnly
        && !input.offline_enforced
        && !input.app_local_only
        && input.cloud_available;

    let mk = |decision, prefer_local_first, reason: String| EconomyRouteDecision {
        decision, prefer_local_first, complexity_score, reason,
    };

    if !cloud_permitted {
        let why = if input.security_profile == SecurityProfile::LocalOnly || input.offline_enforced || input.app_local_only {
            "Local-only policy enforced — staying on $0 Local AI (cloud escalation disabled)."
        } else {
            "No Private Cloud route configured — staying on $0 Local AI."
        };
        let kind = if input.local_available { EconomyDecisionKind::LocalZeroCost } else { EconomyDecisionKind::LocalFallbackCloudBlocked };
        return mk(kind, true, why.into());
    }

    if !input.task_margin_allows_cloud {
        return mk(
            EconomyDecisionKind::LocalFallbackCloudBlocked,
            true,
            "Taskmarket Margin Guard cap reached — staying on $0 Local AI to preserve profit.".into(),
        );
    }

    let local_ctx = input.local_serving_context.unwrap_or(16_384);
    let safe_local_ctx = (u64::from(local_ctx) * 80 / 100) as u32;
    let hard_local_block: Option<String> = if !input.local_available {
        Some("Local runtime unavailable — escalating to Private Cloud.".into())
    } else if input.prior_local_failures >= 1 {
        Some(format!("Local retry #{} failed — escalating to Private Cloud.", input.prior_local_failures))
    } else if input.requires_images && !input.local_supports_vision {
        Some("Image input requested without a qualified local vision target — escalating to Private Cloud.".into())
    } else if input.requires_audio {
        Some("Audio input unsupported locally — escalating to Private Cloud.".into())
    } else if input.requires_tools && !input.local_supports_tools {
        Some("Tool calling requested without a qualified local tool target — escalating to Private Cloud.".into())
    } else if input.estimated_prompt_tokens > safe_local_ctx {
        Some(format!("Prompt (~{} tok) exceeds 80% of local serving context ({local_ctx}) — escalating to Private Cloud.", input.estimated_prompt_tokens))
    } else {
        None
    };

    if matches!(
        input.turn_kind,
        crate::harness_adapt::TurnKind::ToolContinuation | crate::harness_adapt::TurnKind::SideCall
    ) && let Some(pinned) = input.pinned_session_route
    {
        if pinned == crate::security_profile::DoorRoute::Local && hard_local_block.is_none() {
            return mk(
                EconomyDecisionKind::LocalZeroCost,
                true,
                "Keeping session on $0 Local AI during active tool loop to preserve prefix cache.".into(),
            );
        }
        if pinned.is_cloud() {
            return mk(
                EconomyDecisionKind::EscalatePrivateCloud,
                false,
                "Keeping session on Private Cloud during active tool loop to preserve prefix cache.".into(),
            );
        }
    }

    let escalate_reason: Option<String> = hard_local_block.or_else(|| {
        (complexity_score >= 65).then(|| {
            format!("High-complexity turn (score {complexity_score}/100) — escalating to Private Cloud with Private Data Mask.")
        })
    });

    match escalate_reason {
        Some(reason) => mk(EconomyDecisionKind::EscalatePrivateCloud, false, reason),
        None => mk(
            EconomyDecisionKind::LocalZeroCost,
            true,
            format!("Routine turn (score {complexity_score}/100, ~{} tok) fits $0 Local AI — zero cloud spend.", input.estimated_prompt_tokens),
        ),
    }
}

/// Extracts an `EconomyRouteInput` directly from raw OpenAI-shaped request JSON bytes so both Rust
/// `cloak-door` and macOS `Door.swift` (via FFI) share one identical complexity classifier.
#[allow(clippy::too_many_arguments)]
pub fn extract_economy_route_input(
    openai_json: &[u8],
    security_profile: SecurityProfile,
    offline_enforced: bool,
    app_local_only: bool,
    local_available: bool,
    cloud_available: bool,
    local_serving_context: Option<u32>,
    local_supports_vision: bool,
    local_supports_tools: bool,
    prior_local_failures: u32,
    task_margin_allows_cloud: bool,
) -> EconomyRouteInput {
    let v: serde_json::Value = serde_json::from_slice(openai_json).unwrap_or(serde_json::Value::Null);
    let msgs = v.get("messages").and_then(serde_json::Value::as_array);
    let message_count = msgs.map_or(0, Vec::len);
    let mut requires_images = false;
    let mut requires_audio = false;
    let mut total_text_bytes = 0usize;
    let mut last_user_preview = String::new();
    if let Some(arr) = msgs {
        for m in arr {
            let role = m.get("role").and_then(serde_json::Value::as_str).unwrap_or("");
            if let Some(s) = m.get("content").and_then(serde_json::Value::as_str) {
                total_text_bytes += s.len();
                if role == "user" { last_user_preview = s.chars().take(600).collect(); }
            } else if let Some(parts) = m.get("content").and_then(serde_json::Value::as_array) {
                let mut joined = String::new();
                for p in parts {
                    let pt = p.get("type").and_then(serde_json::Value::as_str).unwrap_or("");
                    if matches!(pt, "image_url" | "input_image" | "image") { requires_images = true; }
                    else if matches!(pt, "input_audio" | "audio") { requires_audio = true; }
                    else if let Some(t) = p.get("text").and_then(serde_json::Value::as_str) {
                        total_text_bytes += t.len();
                        if role == "user" && joined.len() < 600 { joined.push_str(t); joined.push(' '); }
                    }
                }
                if role == "user" && !joined.is_empty() { last_user_preview = joined.chars().take(600).collect(); }
            }
        }
    }
    let requires_tools = v.get("tools").and_then(serde_json::Value::as_array).is_some_and(|a| !a.is_empty());
    let requires_structured_output = v.get("response_format").is_some_and(|r| !r.is_null());
    let estimated_prompt_tokens = (total_text_bytes / 4).min(u32::MAX as usize) as u32;
    EconomyRouteInput {
        security_profile, offline_enforced, app_local_only, local_available, cloud_available,
        local_serving_context, local_supports_vision, local_supports_tools,
        requires_images, requires_audio, requires_tools, requires_structured_output,
        estimated_prompt_tokens, message_count, prior_local_failures, last_user_preview,
        task_margin_allows_cloud,
        turn_kind: crate::harness_adapt::TurnKind::NewTurn,
        pinned_session_route: None,
    }
}

// ---- Pillar 3C: Cross-Harness Shared Dead-End Bus + Cloud Scout Watchlist ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct DeadEndRecord {
    pub id: String,
    pub scope: String,
    pub title: String,
    pub attempted_approach: String,
    pub failure_symptom: String,
    pub avoidance_rule: String,
    #[serde(default)] pub tags: Vec<String>,
    #[serde(default)] pub harness_id: Option<String>,
    #[serde(default)] pub model_id: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct RecordDeadEndInput {
    pub scope: String,
    pub title: String,
    pub attempted_approach: String,
    pub failure_symptom: String,
    pub avoidance_rule: String,
    #[serde(default)] pub tags: Vec<String>,
    #[serde(default)] pub harness_id: Option<String>,
    #[serde(default)] pub model_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct PlaybookMemorySearchResult {
    pub winning_hints: Vec<TaskPlaybookEntry>,
    pub known_dead_ends: Vec<DeadEndRecord>,
}

pub fn load_dead_ends(tm_dir: &Path) -> Vec<DeadEndRecord> {
    load_tm_json(tm_dir, "dead_ends.json")
}

pub fn record_dead_end(tm_dir: &Path, input: RecordDeadEndInput, caller_label: Option<&str>) -> Result<DeadEndRecord, TaskmarketError> {
    let scope = scrub_and_truncate(&input.scope, 80);
    let title = scrub_and_truncate(&input.title, 140);
    let attempted_approach = scrub_and_truncate(&input.attempted_approach, 800);
    let failure_symptom = scrub_and_truncate(&input.failure_symptom, 800);
    let avoidance_rule = scrub_and_truncate(&input.avoidance_rule, 600);
    if scope.is_empty() || title.is_empty() || avoidance_rule.is_empty() {
        return Err(TaskmarketError::InvalidState("scope, title, and avoidanceRule are required to record a dead-end.".into()));
    }
    let tags: Vec<String> = input.tags.into_iter().map(|t| scrub_and_truncate(&t, 40)).filter(|t| !t.is_empty()).take(12).collect();
    let rec = DeadEndRecord {
        id: format!("de-{}", &Uuid::new_v4().to_string()[..10]),
        scope, title, attempted_approach, failure_symptom, avoidance_rule, tags,
        harness_id: input.harness_id.or_else(|| caller_label.map(str::to_string)),
        model_id: input.model_id,
        created_at: Utc::now(),
    };
    update_tm_json_locked(tm_dir, "dead_ends.json", |all: &mut Vec<DeadEndRecord>| {
        all.retain(|e| !(e.scope.eq_ignore_ascii_case(&rec.scope) && e.title.eq_ignore_ascii_case(&rec.title)));
        all.insert(0, rec.clone());
        all.truncate(MAX_DEAD_ENDS);
        Ok(((), true))
    })?;
    Ok(rec)
}

pub fn search_playbooks_and_dead_ends(
    tm_dir: &Path,
    playbook: &[TaskPlaybookEntry],
    scope_or_category: Option<&str>,
    query: Option<&str>,
    tags: &[String],
    limit: usize,
) -> PlaybookMemorySearchResult {
    let lim = limit.clamp(1, 20);
    let scope_l = scope_or_category.unwrap_or("").trim().to_ascii_lowercase();
    let q_words: Vec<String> = query.unwrap_or("").split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(|s| s.to_ascii_lowercase()).filter(|s| s.len() >= 3).take(12).collect();
    let tag_set: BTreeSet<String> = tags.iter().map(|t| t.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect();
    let score = |scope_ok: bool, item_tags: &[String], hay: &str| -> Option<usize> {
        let mut sc = if scope_ok { 10 } else { 0 };
        sc += item_tags.iter().filter(|t| tag_set.contains(&t.to_ascii_lowercase())).count() * 4;
        sc += q_words.iter().filter(|w| hay.contains(w.as_str())).count() * 3;
        (sc > 0 || (scope_l.is_empty() && q_words.is_empty() && tag_set.is_empty())).then_some(sc)
    };

    let mut scored_wins: Vec<(usize, &TaskPlaybookEntry)> = playbook.iter().filter(|e| e.accepted).filter_map(|e| {
        let scope_ok = !scope_l.is_empty() && e.category.eq_ignore_ascii_case(&scope_l);
        let hay = format!("{} {} {}", e.category, e.tags.join(" "), e.winning_notes).to_ascii_lowercase();
        score(scope_ok, &e.tags, &hay).map(|sc| (sc, e))
    }).collect();
    scored_wins.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.rating.cmp(&a.1.rating)));
    let winning_hints = scored_wins.into_iter().take(lim).map(|(_, e)| e.clone()).collect();

    let mut scored_dead: Vec<(usize, DeadEndRecord)> = load_dead_ends(tm_dir).into_iter().filter_map(|d| {
        let scope_ok = !scope_l.is_empty() && (d.scope.eq_ignore_ascii_case(&scope_l) || d.scope.to_ascii_lowercase().contains(&scope_l));
        let hay = format!("{} {} {} {} {}", d.scope, d.title, d.attempted_approach, d.failure_symptom, d.avoidance_rule).to_ascii_lowercase();
        score(scope_ok, &d.tags, &hay).map(|sc| (sc, d))
    }).collect();
    scored_dead.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.created_at.cmp(&a.1.created_at)));
    let known_dead_ends = scored_dead.into_iter().take(lim).map(|(_, d)| d).collect();

    PlaybookMemorySearchResult { winning_hints, known_dead_ends }
}

// ---- Zero-Trust 24/7 Cloud Scout Watchlist Alerts ----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct ScoutMatchAlert {
    pub alert_id: String,
    pub task_id: String,
    pub title: String,
    #[serde(default)] pub category: Option<String>,
    pub net_reward_micro_usd: u64,
    pub eligible: bool,
    pub safety_risk_level: String,
    pub scout_label: String,
    pub scout_reason: String,
    #[serde(default)] pub estimated_fit: Option<String>,
    pub verified_locally: bool,
    #[serde(default)] pub dismissed: bool,
    pub created_at: DateTime<Utc>,
}

pub fn load_scout_alerts(tm_dir: &Path) -> Vec<ScoutMatchAlert> {
    load_tm_json(tm_dir, "scout_alerts.json")
}

pub fn record_verified_scout_alert(
    tm_dir: &Path,
    detail: &RichTaskDetail,
    scout_label: &str,
    scout_reason: &str,
    estimated_fit: Option<&str>,
) -> Result<(ScoutMatchAlert, bool), TaskmarketError> {
    let now = Utc::now();
    let clean_reason = scrub_and_truncate(scout_reason, 320);
    let clean_fit = estimated_fit.map(|f| scrub_and_truncate(f, 120)).filter(|s| !s.is_empty());
    update_tm_json_locked(tm_dir, "scout_alerts.json", |all: &mut Vec<ScoutMatchAlert>| {
        if let Some(existing) = all.iter().find(|a| {
            a.task_id == detail.summary.id && (now - a.created_at).num_seconds() < SCOUT_DEDUPE_SECS
        }) {
            return Ok(((existing.clone(), false), false));
        }
        let alert = ScoutMatchAlert {
            alert_id: format!("sc-{}", &Uuid::new_v4().to_string()[..10]),
            task_id: detail.summary.id.clone(),
            title: detail.summary.title.clone(),
            category: detail.summary.category.clone(),
            net_reward_micro_usd: detail.summary.net_reward_micro_usd,
            eligible: detail.summary.eligibility.eligible,
            safety_risk_level: detail.summary.brief_safety.risk_level.clone(),
            scout_label: scout_label.chars().take(64).collect(),
            scout_reason: if clean_reason.is_empty() { "Matched scout criteria.".into() } else { clean_reason },
            estimated_fit: clean_fit,
            verified_locally: true,
            dismissed: false,
            created_at: now,
        };
        all.retain(|a| a.task_id != alert.task_id);
        all.insert(0, alert.clone());
        all.truncate(MAX_SCOUT_ALERTS);
        Ok(((alert, true), true))
    })
}

pub fn dismiss_scout_alert(tm_dir: &Path, alert_id: &str) -> Result<bool, TaskmarketError> {
    let needle = alert_id.trim();
    update_tm_json_locked(tm_dir, "scout_alerts.json", |all: &mut Vec<ScoutMatchAlert>| {
        let mut changed = false;
        for a in all {
            if a.alert_id == needle || a.task_id == needle {
                a.dismissed = true;
                changed = true;
            }
        }
        Ok((changed, changed))
    })
}
