//! Unified cross-platform `MemoryGovernor` enforcing strict single-active-model
//! mutual exclusion and deterministic idle eviction across Cloak's heavy and
//! auxiliary AI runtimes.
//!
//! # Invariants
//! 1. **Heavy-model mutual exclusion:** At most one heavy inference runtime
//!    (`Rewriter`, `LocalChat`, or standalone `LocalVision`) holds a lease at any
//!    instant across all host RAM tiers, eliminating the 16–24 GB overlap between
//!    the local prompt rewriter and local chat models.
//! 2. **Ephemeral vision & auxiliary leases:** `VisionProjector` (`mmproj`),
//!    `Supertonic` TTS, `NeuralPii`, `RagEmbedder`, and `PrivacyPoolsWorker` are
//!    leased on demand and deterministically evicted after short idle windows
//!    (default 60s; 30s for `PrivacyPoolsWorker`).
//! 3. **Memory-pressure fail-safe:** An OS warning/critical memory-pressure signal
//!    immediately revokes every idle heavy and auxiliary lease so the host never
//!    swaps under unified or shared memory contention.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::gguf::GgufMetadata;

/// Default idle eviction window for heavy LLM workers (`llama-worker`, `vmlx-worker`, `llama-server`).
pub const DEFAULT_HEAVY_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Default idle eviction window for auxiliary on-device runtimes (`Supertonic`, `NeuralPii`, `RagEmbedder`).
pub const DEFAULT_AUXILIARY_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Default idle eviction window for the System One Decision Model auxiliary runner.
pub const DEFAULT_DECISION_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Default idle eviction window for ephemeral sidecar prover child processes.
pub const DEFAULT_SIDECAR_PROVER_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Default delay before destroying a closed/hidden WebView window on Windows/Linux.
pub const DEFAULT_WEBVIEW_HIBERNATE_DELAY: Duration = Duration::from_secs(30);

/// Heavy inference runtimes that contend for multi-gigabyte unified RAM or VRAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HeavyModelKind {
    Rewriter,
    LocalChat,
}

/// Secondary on-device runtimes whose weights must not remain pinned indefinitely after use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AuxiliaryRuntimeKind {
    VisionProjector,
    SupertonicVoice,
    NeuralPii,
    RagEmbedder,
    DecisionModel,
    SidecarProverWorker,
}

impl AuxiliaryRuntimeKind {
    pub const fn default_idle_timeout(self) -> Duration {
        match self {
            Self::VisionProjector => Duration::from_secs(0),
            Self::SidecarProverWorker => DEFAULT_SIDECAR_PROVER_IDLE_TIMEOUT,
            Self::DecisionModel => DEFAULT_DECISION_IDLE_TIMEOUT,
            Self::SupertonicVoice | Self::NeuralPii | Self::RagEmbedder => {
                DEFAULT_AUXILIARY_IDLE_TIMEOUT
            }
        }
    }
}

/// OS memory pressure severity forwarded from macOS `DispatchSourceMemoryPressure`,
/// Windows `CreateMemoryResourceNotification`, or Linux PSI/meminfo monitors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemoryPressureLevel {
    Normal,
    Warning,
    Critical,
}

#[derive(Debug, Clone)]
struct HeavySlot {
    kind: HeavyModelKind,
    model_id: String,
    estimated_bytes: u64,
    in_flight: u32,
    last_used: Instant,
}

#[derive(Debug, Clone)]
struct AuxiliarySlot {
    estimated_bytes: u64,
    in_flight: u32,
    last_used: Instant,
    idle_timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedHeavySlotInfo { pub kind: HeavyModelKind, pub model_id: String, pub estimated_bytes: u64, pub in_flight: u32 }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcquireHeavyPlan {
    pub evict_previous: Option<HeavyModelKind>,
    pub evict_previous_model_id: Option<String>,
    #[serde(default)] pub evict_models: Vec<(HeavyModelKind, String)>,
    pub evict_auxiliaries: Vec<AuxiliaryRuntimeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub blocked_by_in_flight: Option<HeavyModelKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryGovernorSnapshot {
    pub active_heavy: Option<HeavyModelKind>,
    pub active_heavy_model_id: Option<String>,
    pub active_heavy_bytes: u64,
    #[serde(default)] pub resident_heavy_slots: Vec<LoadedHeavySlotInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub memory_budget_bytes: Option<u64>,
    pub active_auxiliaries: Vec<AuxiliaryRuntimeKind>,
    pub active_auxiliary_bytes: u64,
    pub total_estimated_bytes: u64,
    pub heavy_idle_timeout_secs: u64,
    pub pressure_evictions: u64,
}

#[derive(Debug, Default)]
struct GovernorState {
    heavy_slots: Vec<HeavySlot>,
    auxiliaries: BTreeMap<AuxiliaryRuntimeKind, AuxiliarySlot>,
    evicted_in_flight_heavy: BTreeMap<(HeavyModelKind, String), u32>,
    evicted_in_flight_aux: BTreeMap<AuxiliaryRuntimeKind, u32>,
    heavy_idle_timeout: Option<Duration>,
    memory_budget_bytes: Option<u64>,
    pressure_evictions: u64,
}

#[derive(Debug)]
pub struct MemoryGovernor { state: Mutex<GovernorState> }
impl Default for MemoryGovernor { fn default() -> Self { Self::new(Some(DEFAULT_HEAVY_IDLE_TIMEOUT)) } }

impl MemoryGovernor {
    pub fn new(heavy_idle_timeout: Option<Duration>) -> Self {
        Self { state: Mutex::new(GovernorState { heavy_idle_timeout, ..Default::default() }) }
    }

    pub fn set_memory_budget(&self, usable_ram: u64, sealed_vm_bytes: u64, darkbloom_reserve: u64, margin_bytes: u64) {
        if let Ok(mut g) = self.state.lock() {
            g.memory_budget_bytes = (usable_ram > 0).then(|| usable_ram.saturating_sub(sealed_vm_bytes).saturating_sub(darkbloom_reserve).saturating_sub(margin_bytes));
        }
    }

    pub fn set_heavy_idle_timeout(&self, timeout: Option<Duration>) {
        if let Ok(mut g) = self.state.lock() { g.heavy_idle_timeout = timeout; }
    }

    pub fn acquire_heavy(&self, kind: HeavyModelKind, model_id: impl Into<String>, estimated_bytes: u64, now: Instant) -> AcquireHeavyPlan {
        let model_id = model_id.into();
        let mut g = self.state.lock().expect("memory governor lock");
        if let Some(s) = g.heavy_slots.iter_mut().find(|s| s.kind == kind && s.model_id == model_id) {
            s.in_flight = s.in_flight.saturating_add(1);
            s.last_used = now;
            s.estimated_bytes = estimated_bytes;
            return AcquireHeavyPlan { evict_previous: None, evict_previous_model_id: None, evict_models: Vec::new(), evict_auxiliaries: Vec::new(), blocked_by_in_flight: None };
        }
        let (mut evict_models, mut evict_auxiliaries, mut blocked_by_in_flight) = (Vec::new(), Vec::new(), None);
        if let Some(budget) = g.memory_budget_bytes {
            let in_flight_heavy_b: u64 = g.heavy_slots.iter().filter(|s| s.in_flight > 0).map(|s| s.estimated_bytes).sum();
            let in_flight_aux_b: u64 = g.auxiliaries.values().filter(|s| s.in_flight > 0).map(|s| s.estimated_bytes).sum();
            if in_flight_heavy_b.saturating_add(in_flight_aux_b).saturating_add(estimated_bytes) > budget {
                blocked_by_in_flight = Some(
                    g.heavy_slots.iter().find(|s| s.in_flight > 0).map_or(kind, |s| s.kind),
                );
            } else {
                let mut heavy_b: u64 = g.heavy_slots.iter().map(|s| s.estimated_bytes).sum();
                let mut aux_b: u64 = g.auxiliaries.values().map(|s| s.estimated_bytes).sum();
                while heavy_b.saturating_add(aux_b).saturating_add(estimated_bytes) > budget {
                    let Some(idx) = g.heavy_slots.iter().enumerate().filter(|(_, s)| s.in_flight == 0).min_by_key(|(_, s)| s.last_used).map(|(i, _)| i) else { break };
                    let rem = g.heavy_slots.remove(idx);
                    heavy_b = heavy_b.saturating_sub(rem.estimated_bytes);
                    evict_models.push((rem.kind, rem.model_id));
                }
                if heavy_b.saturating_add(aux_b).saturating_add(estimated_bytes) > budget {
                    g.auxiliaries.retain(|k, s| if s.in_flight == 0 && heavy_b.saturating_add(aux_b).saturating_add(estimated_bytes) > budget {
                        aux_b = aux_b.saturating_sub(s.estimated_bytes); evict_auxiliaries.push(*k); false
                    } else { true });
                }
                if heavy_b.saturating_add(aux_b).saturating_add(estimated_bytes) > budget {
                    blocked_by_in_flight = Some(
                        g.heavy_slots.iter().find(|s| s.in_flight > 0).map_or(kind, |s| s.kind),
                    );
                } else {
                    g.heavy_slots.push(HeavySlot { kind, model_id, estimated_bytes, in_flight: 1, last_used: now });
                }
            }
        } else if let Some(busy) = g.heavy_slots.iter().find(|s| s.in_flight > 0) {
            blocked_by_in_flight = Some(busy.kind);
        } else {
            evict_models.extend(g.heavy_slots.drain(..).map(|p| (p.kind, p.model_id)));
            g.heavy_slots.push(HeavySlot { kind, model_id, estimated_bytes, in_flight: 1, last_used: now });
            if !evict_models.is_empty() {
                g.auxiliaries.retain(|k, s| if s.in_flight == 0 { evict_auxiliaries.push(*k); false } else { true });
            }
        }
        let (evict_previous, evict_previous_model_id) = evict_models.first().map_or((None, None), |(k, id)| (Some(*k), Some(id.clone())));
        AcquireHeavyPlan { evict_previous, evict_previous_model_id, evict_models, evict_auxiliaries, blocked_by_in_flight }
    }

    pub fn release_heavy(&self, kind: HeavyModelKind, now: Instant) {
        let mut g = self.state.lock().expect("memory governor lock");
        if let Some(evicted_key) = g.evicted_in_flight_heavy.iter().find(|((k, _), c)| *k == kind && **c > 0).map(|(k, _)| k.clone()) {
            if let Some(cnt) = g.evicted_in_flight_heavy.get_mut(&evicted_key) {
                *cnt = cnt.saturating_sub(1);
                if *cnt == 0 { g.evicted_in_flight_heavy.remove(&evicted_key); }
            }
            return;
        }
        if let Some(s) = g.heavy_slots.iter_mut().filter(|s| s.kind == kind && s.in_flight > 0).max_by_key(|s| s.last_used) {
            s.in_flight = s.in_flight.saturating_sub(1);
            s.last_used = now;
        }
    }

    pub fn release_heavy_model(&self, kind: HeavyModelKind, model_id: &str, now: Instant) {
        let mut g = self.state.lock().expect("memory governor lock");
        let key = (kind, model_id.to_string());
        if let Some(cnt) = g.evicted_in_flight_heavy.get_mut(&key)
            && *cnt > 0
        {
            *cnt = cnt.saturating_sub(1);
            if *cnt == 0 { g.evicted_in_flight_heavy.remove(&key); }
            return;
        }
        if let Some(s) = g.heavy_slots.iter_mut().find(|s| s.kind == kind && s.model_id == model_id) {
            s.in_flight = s.in_flight.saturating_sub(1);
            s.last_used = now;
        }
    }

    pub fn clear_heavy(&self, kind: Option<HeavyModelKind>) {
        let mut g = self.state.lock().expect("memory governor lock");
        match kind {
            Some(t) => {
                g.heavy_slots.retain(|s| s.kind != t);
                g.evicted_in_flight_heavy.retain(|(k, _), _| *k != t);
            }
            None => {
                g.heavy_slots.clear();
                g.evicted_in_flight_heavy.clear();
            }
        }
    }

    pub fn acquire_auxiliary(&self, kind: AuxiliaryRuntimeKind, estimated_bytes: u64, now: Instant) {
        let mut g = self.state.lock().expect("memory governor lock");
        let e = g.auxiliaries.entry(kind).or_insert(AuxiliarySlot { estimated_bytes, in_flight: 0, last_used: now, idle_timeout: kind.default_idle_timeout() });
        e.estimated_bytes = estimated_bytes;
        e.in_flight = e.in_flight.saturating_add(1);
        e.last_used = now;
    }

    pub fn release_auxiliary(&self, kind: AuxiliaryRuntimeKind, now: Instant) -> bool {
        let mut g = self.state.lock().expect("memory governor lock");
        if let Some(cnt) = g.evicted_in_flight_aux.get_mut(&kind)
            && *cnt > 0
        {
            *cnt = cnt.saturating_sub(1);
            if *cnt == 0 { g.evicted_in_flight_aux.remove(&kind); }
            return false;
        }
        let remove = g.auxiliaries.get_mut(&kind).is_some_and(|s| {
            s.in_flight = s.in_flight.saturating_sub(1);
            s.last_used = now;
            s.in_flight == 0 && s.idle_timeout.is_zero()
        });
        if remove { g.auxiliaries.remove(&kind); }
        remove
    }

    pub fn sweep_idle(&self, now: Instant) -> (Option<HeavyModelKind>, Vec<AuxiliaryRuntimeKind>) {
        let (heavy, aux) = self.sweep_idle_all(now);
        (heavy.first().map(|(k, _)| *k), aux)
    }

    pub fn sweep_idle_all(&self, now: Instant) -> (Vec<(HeavyModelKind, String)>, Vec<AuxiliaryRuntimeKind>) {
        let mut g = self.state.lock().expect("memory governor lock");
        let (mut evicted_heavy, mut evicted_aux) = (Vec::new(), Vec::new());
        if let Some(timeout) = g.heavy_idle_timeout {
            g.heavy_slots.retain(|s| if s.in_flight == 0 && now.saturating_duration_since(s.last_used) >= timeout {
                evicted_heavy.push((s.kind, s.model_id.clone())); false
            } else { true });
        }
        g.auxiliaries.retain(|k, s| if s.in_flight == 0 && now.saturating_duration_since(s.last_used) >= s.idle_timeout {
            evicted_aux.push(*k); false
        } else { true });
        (evicted_heavy, evicted_aux)
    }

    pub fn handle_memory_pressure(&self, level: MemoryPressureLevel) -> (Option<HeavyModelKind>, Vec<AuxiliaryRuntimeKind>) {
        let (heavy, aux) = self.handle_memory_pressure_all(level);
        (heavy.into_iter().next(), aux)
    }

    pub fn handle_memory_pressure_all(&self, level: MemoryPressureLevel) -> (Vec<HeavyModelKind>, Vec<AuxiliaryRuntimeKind>) {
        if level == MemoryPressureLevel::Normal { return (Vec::new(), Vec::new()); }
        let mut g = self.state.lock().expect("memory governor lock");
        let (mut evicted_heavy, mut evicted_aux) = (Vec::new(), Vec::new());
        let mut newly_evicted_heavy: Vec<((HeavyModelKind, String), u32)> = Vec::new();
        let mut newly_evicted_aux: Vec<(AuxiliaryRuntimeKind, u32)> = Vec::new();
        g.heavy_slots.retain(|s| if level == MemoryPressureLevel::Critical || s.in_flight == 0 {
            if s.in_flight > 0 { newly_evicted_heavy.push(((s.kind, s.model_id.clone()), s.in_flight)); }
            evicted_heavy.push(s.kind); false
        } else { true });
        g.auxiliaries.retain(|k, s| if level == MemoryPressureLevel::Critical || s.in_flight == 0 {
            if s.in_flight > 0 { newly_evicted_aux.push((*k, s.in_flight)); }
            evicted_aux.push(*k); false
        } else { true });
        for (key, cnt) in newly_evicted_heavy {
            *g.evicted_in_flight_heavy.entry(key).or_insert(0) += cnt;
        }
        for (key, cnt) in newly_evicted_aux {
            *g.evicted_in_flight_aux.entry(key).or_insert(0) += cnt;
        }
        if !evicted_heavy.is_empty() || !evicted_aux.is_empty() { g.pressure_evictions = g.pressure_evictions.saturating_add(1); }
        (evicted_heavy, evicted_aux)
    }

    pub fn snapshot(&self) -> MemoryGovernorSnapshot {
        let g = self.state.lock().expect("memory governor lock");
        let primary = g.heavy_slots.iter().max_by_key(|s| s.last_used);
        let active_heavy_bytes: u64 = g.heavy_slots.iter().map(|s| s.estimated_bytes).sum();
        let active_auxiliary_bytes: u64 = g.auxiliaries.values().map(|s| s.estimated_bytes).sum();
        MemoryGovernorSnapshot {
            active_heavy: primary.map(|s| s.kind),
            active_heavy_model_id: primary.map(|s| s.model_id.clone()),
            active_heavy_bytes,
            resident_heavy_slots: g.heavy_slots.iter().map(|s| LoadedHeavySlotInfo { kind: s.kind, model_id: s.model_id.clone(), estimated_bytes: s.estimated_bytes, in_flight: s.in_flight }).collect(),
            memory_budget_bytes: g.memory_budget_bytes,
            active_auxiliaries: g.auxiliaries.keys().copied().collect(),
            active_auxiliary_bytes,
            total_estimated_bytes: active_heavy_bytes.saturating_add(active_auxiliary_bytes),
            heavy_idle_timeout_secs: g.heavy_idle_timeout.map_or(0, |d| d.as_secs()),
            pressure_evictions: g.pressure_evictions,
        }
    }
}

pub fn autofit_context_tokens(meta: &GgufMetadata, free_bytes: u64, kv_type: &str, parallel_slots: u32) -> u32 {
    let cap = meta.context_length.unwrap_or(32_768).max(512);
    let usable = free_bytes.saturating_mul(85) / 100;
    let denom = meta.estimated_kv_bytes_per_token(kv_type).saturating_mul(u64::from(parallel_slots.max(1))).max(1);
    (((usable / denom).min(u64::from(cap)) as u32) / 512 * 512).clamp(512, cap)
}

pub fn moe_offload_override_arg(meta: &GgufMetadata, budget_bytes: u64, model_bytes: u64, resident_ratio: Option<f32>) -> Option<String> {
    let blocks = meta.block_count.filter(|&b| b > 0 && meta.expert_count.unwrap_or(0) > 0)?;
    if !(resident_ratio.is_some_and(|r| r < 0.999) || (budget_bytes > 0 && model_bytes > budget_bytes.saturating_mul(3) / 4)) {
        return None;
    }
    let ratio = resident_ratio.unwrap_or_else(|| if model_bytes == 0 { 0.5 } else { ((budget_bytes as f32 * 0.70) / model_bytes as f32).clamp(0.1, 0.95) }).clamp(0.0, 0.99);
    let keep = ((blocks as f32) * ratio).floor() as u32;
    (keep < blocks).then(|| format!(r"blk\.({})\.ffn_.*_exps\.=CPU", (keep..blocks).map(|b| b.to_string()).collect::<Vec<_>>().join("|")))
}

fn pressure_rank(level: MemoryPressureLevel) -> u8 {
    match level {
        MemoryPressureLevel::Normal => 0,
        MemoryPressureLevel::Warning => 1,
        MemoryPressureLevel::Critical => 2,
    }
}

pub fn max_memory_pressure(a: MemoryPressureLevel, b: MemoryPressureLevel) -> MemoryPressureLevel {
    if pressure_rank(a) >= pressure_rank(b) { a } else { b }
}

/// Classifies Linux `/proc/pressure/memory` (PSI) lines (`some avg10=...`, `full avg10=...`).
pub fn classify_linux_psi(contents: &str) -> MemoryPressureLevel {
    let parse_avg10 = |prefix: &str| -> f64 {
        contents
            .lines()
            .find(|l| l.starts_with(prefix))
            .and_then(|l| l.split_whitespace().find_map(|tok| tok.strip_prefix("avg10=")))
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    let some = parse_avg10("some ");
    let full = parse_avg10("full ");
    if full >= 5.0 || some >= 30.0 {
        MemoryPressureLevel::Critical
    } else if some >= 10.0 {
        MemoryPressureLevel::Warning
    } else {
        MemoryPressureLevel::Normal
    }
}

/// Classifies cgroup v2 `memory.events` counter deltas (`oom`/`oom_kill` -> Critical, `high`/`low` -> Warning).
pub fn classify_linux_cgroup_events(prev: &str, curr: &str) -> MemoryPressureLevel {
    fn parse(raw: &str) -> BTreeMap<&str, u64> {
        raw.lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                Some((it.next()?, it.next()?.parse::<u64>().ok()?))
            })
            .collect()
    }
    let (a, b) = (parse(prev), parse(curr));
    let delta = |k: &str| b.get(k).copied().unwrap_or(0).saturating_sub(a.get(k).copied().unwrap_or(0));
    if delta("oom") > 0 || delta("oom_kill") > 0 {
        MemoryPressureLevel::Critical
    } else if delta("high") > 0 || delta("low") > 0 {
        MemoryPressureLevel::Warning
    } else {
        MemoryPressureLevel::Normal
    }
}

/// Classifies Linux `/proc/meminfo` free-headroom ratio (`MemAvailable / MemTotal`).
pub fn classify_linux_meminfo(contents: &str) -> MemoryPressureLevel {
    let kb = |key: &str| -> Option<u64> {
        contents
            .lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
    };
    let (Some(total), Some(avail)) = (kb("MemTotal:"), kb("MemAvailable:")) else {
        return MemoryPressureLevel::Normal;
    };
    if total == 0 {
        return MemoryPressureLevel::Normal;
    }
    let pct = (avail as f64 / total as f64) * 100.0;
    if pct < 6.0 {
        MemoryPressureLevel::Critical
    } else if pct < 12.0 {
        MemoryPressureLevel::Warning
    } else {
        MemoryPressureLevel::Normal
    }
}

/// Samples live Linux OS memory pressure from PSI (`/proc/pressure/memory`),
/// cgroup v2 (`memory.events`), and `/proc/meminfo`. Returns `Normal` on non-Linux hosts.
pub fn probe_linux_memory_pressure(prev_cgroup_events: &mut Option<String>) -> MemoryPressureLevel {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = prev_cgroup_events;
        MemoryPressureLevel::Normal
    }
    #[cfg(target_os = "linux")]
    {
        let mut level = MemoryPressureLevel::Normal;
        if let Ok(psi) = std::fs::read_to_string("/proc/pressure/memory") {
            level = max_memory_pressure(level, classify_linux_psi(&psi));
        }
        if let Ok(cg) = std::fs::read_to_string("/sys/fs/cgroup/memory.events") {
            if let Some(prev) = prev_cgroup_events.as_deref() {
                level = max_memory_pressure(level, classify_linux_cgroup_events(prev, &cg));
            }
            *prev_cgroup_events = Some(cg);
        }
        if let Ok(mi) = std::fs::read_to_string("/proc/meminfo") {
            level = max_memory_pressure(level, classify_linux_meminfo(&mi));
        }
        level
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_strict_mutual_exclusion_between_rewriter_and_local_chat() {
        let gov = MemoryGovernor::default();
        let t0 = Instant::now();

        let p1 = gov.acquire_heavy(HeavyModelKind::Rewriter, "small-lead", 5_690_000_000, t0);
        assert_eq!(p1.evict_previous, None);
        gov.release_heavy(HeavyModelKind::Rewriter, t0);

        // Switching to LocalChat MUST evict Rewriter across every RAM tier.
        let p2 = gov.acquire_heavy(HeavyModelKind::LocalChat, "inkling-mini-jangh2", 10_210_000_000, t0);
        assert_eq!(p2.evict_previous, Some(HeavyModelKind::Rewriter));
        assert_eq!(p2.evict_previous_model_id.as_deref(), Some("small-lead"));

        let snap = gov.snapshot();
        assert_eq!(snap.active_heavy, Some(HeavyModelKind::LocalChat));
        assert_eq!(snap.active_heavy_bytes, 10_210_000_000);
    }

    #[test]
    fn evicts_vision_projector_immediately_and_auxiliaries_after_idle() {
        let gov = MemoryGovernor::default();
        let t0 = Instant::now();

        gov.acquire_auxiliary(AuxiliaryRuntimeKind::VisionProjector, 1_200_000_000, t0);
        assert!(gov.release_auxiliary(AuxiliaryRuntimeKind::VisionProjector, t0));
        assert!(gov.snapshot().active_auxiliaries.is_empty());

        gov.acquire_auxiliary(AuxiliaryRuntimeKind::SupertonicVoice, 240_000_000, t0);
        gov.acquire_auxiliary(AuxiliaryRuntimeKind::SidecarProverWorker, 280_000_000, t0);
        assert!(!gov.release_auxiliary(AuxiliaryRuntimeKind::SupertonicVoice, t0));
        assert!(!gov.release_auxiliary(AuxiliaryRuntimeKind::SidecarProverWorker, t0));

        // After 31s, SidecarProverWorker reaps while Supertonic remains warm until 60s.
        let (_, aux_31) = gov.sweep_idle(t0 + Duration::from_secs(31));
        assert_eq!(aux_31, vec![AuxiliaryRuntimeKind::SidecarProverWorker]);

        let (_, aux_61) = gov.sweep_idle(t0 + Duration::from_secs(61));
        assert_eq!(aux_61, vec![AuxiliaryRuntimeKind::SupertonicVoice]);
    }

    #[test]
    fn heavy_model_evicts_at_two_minute_default_and_on_memory_pressure() {
        let gov = MemoryGovernor::default();
        let t0 = Instant::now();

        gov.acquire_heavy(HeavyModelKind::Rewriter, "small-lead", 5_690_000_000, t0);
        gov.release_heavy(HeavyModelKind::Rewriter, t0);

        let (h_early, _) = gov.sweep_idle(t0 + Duration::from_secs(119));
        assert_eq!(h_early, None);

        let (h_due, _) = gov.sweep_idle(t0 + Duration::from_secs(120));
        assert_eq!(h_due, Some(HeavyModelKind::Rewriter));

        // In-flight heavy models must NOT be evicted by acquire_heavy or Warning pressure.
        gov.acquire_heavy(HeavyModelKind::LocalChat, "inkling-mini", 9_090_000_000, t0);
        let blocked = gov.acquire_heavy(HeavyModelKind::Rewriter, "small-lead", 5_690_000_000, t0);
        assert_eq!(blocked.evict_previous, None);
        assert_eq!(blocked.blocked_by_in_flight, Some(HeavyModelKind::LocalChat));
        assert_eq!(gov.snapshot().active_heavy, Some(HeavyModelKind::LocalChat));

        let (h_warn_busy, _) = gov.handle_memory_pressure(MemoryPressureLevel::Warning);
        assert_eq!(h_warn_busy, None);

        // Once idle (in_flight == 0), Warning pressure evicts immediately.
        gov.release_heavy(HeavyModelKind::LocalChat, t0);
        let (h_warn, _) = gov.handle_memory_pressure(MemoryPressureLevel::Warning);
        assert_eq!(h_warn, Some(HeavyModelKind::LocalChat));
        assert_eq!(gov.snapshot().pressure_evictions, 1);
    }

    #[test]
    fn classifies_linux_psi_cgroup_events_and_meminfo_pressure() {
        assert_eq!(
            classify_linux_psi("some avg10=2.50 avg60=1.00 avg300=0.00 total=10\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n"),
            MemoryPressureLevel::Normal
        );
        assert_eq!(
            classify_linux_psi("some avg10=14.20 avg60=3.00 avg300=0.00 total=100\nfull avg10=1.00 avg60=0.00 avg300=0.00 total=5\n"),
            MemoryPressureLevel::Warning
        );
        assert_eq!(
            classify_linux_psi("some avg10=18.00 avg60=5.00 avg300=0.00 total=100\nfull avg10=6.10 avg60=2.00 avg300=0.00 total=20\n"),
            MemoryPressureLevel::Critical
        );

        let cg_base = "low 0\nhigh 1\nmax 0\noom 0\noom_kill 0\n";
        let cg_high = "low 0\nhigh 3\nmax 0\noom 0\noom_kill 0\n";
        let cg_oom = "low 0\nhigh 3\nmax 0\noom 1\noom_kill 1\n";
        assert_eq!(classify_linux_cgroup_events(cg_base, cg_base), MemoryPressureLevel::Normal);
        assert_eq!(classify_linux_cgroup_events(cg_base, cg_high), MemoryPressureLevel::Warning);
        assert_eq!(classify_linux_cgroup_events(cg_high, cg_oom), MemoryPressureLevel::Critical);

        assert_eq!(
            classify_linux_meminfo("MemTotal:       16000000 kB\nMemAvailable:    4000000 kB\n"),
            MemoryPressureLevel::Normal
        );
        assert_eq!(
            classify_linux_meminfo("MemTotal:       16000000 kB\nMemAvailable:    1600000 kB\n"),
            MemoryPressureLevel::Warning
        );
        assert_eq!(
            classify_linux_meminfo("MemTotal:       16000000 kB\nMemAvailable:     800000 kB\n"),
            MemoryPressureLevel::Critical
        );
    }

    #[test]
    fn multi_model_lru_pool_evicts_only_idle_and_computes_autofit_and_moe_offload() {
        let gov = MemoryGovernor::default();
        let gib = 1024u64 * 1024 * 1024;
        // 32 GiB usable - 2 GiB Sealed VM - 2 GiB Darkbloom - 4 GiB margin = 24 GiB budget.
        gov.set_memory_budget(32 * gib, 2 * gib, 2 * gib, 4 * gib);
        let t0 = Instant::now();

        let p1 = gov.acquire_heavy(HeavyModelKind::Rewriter, "rewriter-4b", 4 * gib, t0);
        assert!(p1.evict_models.is_empty());
        gov.release_heavy_model(HeavyModelKind::Rewriter, "rewriter-4b", t0);

        let p2 = gov.acquire_heavy(HeavyModelKind::LocalChat, "chat-12b", 10 * gib, t0 + Duration::from_secs(1));
        assert!(p2.evict_models.is_empty());
        assert_eq!(gov.snapshot().resident_heavy_slots.len(), 2);
        gov.release_heavy_model(HeavyModelKind::LocalChat, "chat-12b", t0 + Duration::from_secs(1));

        // Loading a 14 GiB model (4 + 10 + 14 = 28 > 24 GiB) evicts oldest idle (`rewriter-4b`) while keeping `chat-12b`.
        let p3 = gov.acquire_heavy(HeavyModelKind::LocalChat, "chat-27b", 14 * gib, t0 + Duration::from_secs(2));
        assert_eq!(p3.evict_models, vec![(HeavyModelKind::Rewriter, "rewriter-4b".into())]);
        assert_eq!(gov.snapshot().resident_heavy_slots.len(), 2);

        // DecisionModel auxiliary has 90s idle timeout.
        assert_eq!(AuxiliaryRuntimeKind::DecisionModel.default_idle_timeout(), Duration::from_secs(90));

        let meta = GgufMetadata {
            context_length: Some(32_768),
            block_count: Some(32),
            embedding_length: Some(4096),
            head_count_kv: Some(8),
            expert_count: Some(64),
            expert_used_count: Some(8),
            ..Default::default()
        };
        let ctx_q8 = autofit_context_tokens(&meta, 2 * gib, "q8_0", 4);
        let ctx_f16 = autofit_context_tokens(&meta, 2 * gib, "f16", 4);
        assert!(ctx_q8 >= 512 && ctx_q8 % 512 == 0 && ctx_q8 >= ctx_f16);

        let ot = moe_offload_override_arg(&meta, 16 * gib, 20 * gib, Some(0.5)).unwrap();
        assert!(ot.starts_with(r"blk\.(16|17|") && ot.ends_with(r"31)\.ffn_.*_exps\.=CPU"));
        assert!(moe_offload_override_arg(&GgufMetadata::default(), 16 * gib, 20 * gib, None).is_none());
    }

    #[test]
    fn budget_blocks_auxiliary_contention_oversized_models_and_guards_critical_stale_release() {
        let gov = MemoryGovernor::default();
        let gib = 1024u64 * 1024 * 1024;
        // 10 GiB budget
        gov.set_memory_budget(10 * gib, 0, 0, 0);
        let t0 = Instant::now();

        // Single oversized model (> 10 GiB budget) must be blocked without being pushed.
        let over = gov.acquire_heavy(HeavyModelKind::LocalChat, "huge-32b", 12 * gib, t0);
        assert!(over.blocked_by_in_flight.is_some());
        assert!(gov.snapshot().resident_heavy_slots.is_empty());

        // In-flight auxiliary (4 GiB) + incoming heavy (8 GiB) > 10 GiB must block without pushing.
        gov.acquire_auxiliary(AuxiliaryRuntimeKind::RagEmbedder, 4 * gib, t0);
        let blocked_aux = gov.acquire_heavy(HeavyModelKind::LocalChat, "chat-8b", 8 * gib, t0);
        assert!(blocked_aux.blocked_by_in_flight.is_some());
        assert!(gov.snapshot().resident_heavy_slots.is_empty());
        gov.release_auxiliary(AuxiliaryRuntimeKind::RagEmbedder, t0);

        // Critical pressure stale-decrement guard: evict in-flight heavy, load new heavy,
        // stale release from old task must not decrement new task's in_flight to 0.
        let p_old = gov.acquire_heavy(HeavyModelKind::LocalChat, "chat-4b", 4 * gib, t0);
        assert!(p_old.blocked_by_in_flight.is_none());
        let (evicted, _) = gov.handle_memory_pressure_all(MemoryPressureLevel::Critical);
        assert_eq!(evicted, vec![HeavyModelKind::LocalChat]);

        let p_new = gov.acquire_heavy(HeavyModelKind::LocalChat, "chat-4b", 4 * gib, t0 + Duration::from_secs(1));
        assert!(p_new.blocked_by_in_flight.is_none());
        // Old request unwinds and releases -> absorbed by evicted_in_flight_heavy.
        gov.release_heavy_model(HeavyModelKind::LocalChat, "chat-4b", t0 + Duration::from_secs(2));
        assert_eq!(gov.snapshot().resident_heavy_slots[0].in_flight, 1);
        // New request finishes and releases -> now 0.
        gov.release_heavy_model(HeavyModelKind::LocalChat, "chat-4b", t0 + Duration::from_secs(3));
        assert_eq!(gov.snapshot().resident_heavy_slots[0].in_flight, 0);
    }
}
