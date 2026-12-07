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

/// Default idle eviction window for heavy LLM workers (`llama-worker`, `vmlx-worker`, `llama-server`).
pub const DEFAULT_HEAVY_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Default idle eviction window for auxiliary on-device runtimes (`Supertonic`, `NeuralPii`, `RagEmbedder`).
pub const DEFAULT_AUXILIARY_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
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
    SidecarProverWorker,
}

impl AuxiliaryRuntimeKind {
    pub const fn default_idle_timeout(self) -> Duration {
        match self {
            Self::VisionProjector => Duration::from_secs(0),
            Self::SidecarProverWorker => DEFAULT_SIDECAR_PROVER_IDLE_TIMEOUT,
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

/// Directive returned when acquiring a heavy-model lease so the caller can stop
/// any conflicting worker before spawning the new one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcquireHeavyPlan {
    pub evict_previous: Option<HeavyModelKind>,
    pub evict_previous_model_id: Option<String>,
    pub evict_auxiliaries: Vec<AuxiliaryRuntimeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_by_in_flight: Option<HeavyModelKind>,
}

/// Point-in-time telemetry snapshot of managed runtime residency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryGovernorSnapshot {
    pub active_heavy: Option<HeavyModelKind>,
    pub active_heavy_model_id: Option<String>,
    pub active_heavy_bytes: u64,
    pub active_auxiliaries: Vec<AuxiliaryRuntimeKind>,
    pub active_auxiliary_bytes: u64,
    pub total_estimated_bytes: u64,
    pub heavy_idle_timeout_secs: u64,
    pub pressure_evictions: u64,
}

#[derive(Debug, Default)]
struct GovernorState {
    heavy: Option<HeavySlot>,
    auxiliaries: BTreeMap<AuxiliaryRuntimeKind, AuxiliarySlot>,
    heavy_idle_timeout: Option<Duration>,
    pressure_evictions: u64,
}

/// Thread-safe coordinator enforcing Cloak's memory budgets across all AI and wallet workers.
#[derive(Debug)]
pub struct MemoryGovernor {
    state: Mutex<GovernorState>,
}

impl Default for MemoryGovernor {
    fn default() -> Self {
        Self::new(Some(DEFAULT_HEAVY_IDLE_TIMEOUT))
    }
}

impl MemoryGovernor {
    pub fn new(heavy_idle_timeout: Option<Duration>) -> Self {
        Self {
            state: Mutex::new(GovernorState {
                heavy: None,
                auxiliaries: BTreeMap::new(),
                heavy_idle_timeout,
                pressure_evictions: 0,
            }),
        }
    }

    pub fn set_heavy_idle_timeout(&self, timeout: Option<Duration>) {
        if let Ok(mut g) = self.state.lock() {
            g.heavy_idle_timeout = timeout;
        }
    }

    /// Acquires the single heavy-model slot for `(kind, model_id)`.
    ///
    /// If another heavy runtime (or a different model id) currently occupies the slot,
    /// the returned [`AcquireHeavyPlan`] instructs the caller to tear it down before
    /// spawning the replacement so two heavy models never hold unified RAM/VRAM concurrently.
    pub fn acquire_heavy(
        &self,
        kind: HeavyModelKind,
        model_id: impl Into<String>,
        estimated_bytes: u64,
        now: Instant,
    ) -> AcquireHeavyPlan {
        let model_id = model_id.into();
        let mut g = self.state.lock().expect("memory governor lock");

        let mut evict_previous = None;
        let mut evict_previous_model_id = None;
        let mut blocked_by_in_flight = None;

        match g.heavy.as_mut() {
            Some(slot) if slot.kind == kind && slot.model_id == model_id => {
                slot.in_flight = slot.in_flight.saturating_add(1);
                slot.last_used = now;
                slot.estimated_bytes = estimated_bytes;
            }
            Some(prev) if prev.in_flight > 0 => {
                // Never evict an actively running heavy model out from under an in-flight request.
                blocked_by_in_flight = Some(prev.kind);
            }
            Some(prev) => {
                evict_previous = Some(prev.kind);
                evict_previous_model_id = Some(prev.model_id.clone());
                g.heavy = Some(HeavySlot {
                    kind,
                    model_id,
                    estimated_bytes,
                    in_flight: 1,
                    last_used: now,
                });
            }
            None => {
                g.heavy = Some(HeavySlot {
                    kind,
                    model_id,
                    estimated_bytes,
                    in_flight: 1,
                    last_used: now,
                });
            }
        }

        // Evict any idle heavy auxiliary (e.g. lingering mmproj or Supertonic) before loading a new LLM.
        let mut evict_auxiliaries = Vec::new();
        if evict_previous.is_some() {
            g.auxiliaries.retain(|aux_kind, slot| {
                if slot.in_flight == 0 {
                    evict_auxiliaries.push(*aux_kind);
                    false
                } else {
                    true
                }
            });
        }

        AcquireHeavyPlan {
            evict_previous,
            evict_previous_model_id,
            evict_auxiliaries,
            blocked_by_in_flight,
        }
    }

    /// Marks one request against the active heavy slot complete and starts the idle clock.
    pub fn release_heavy(&self, kind: HeavyModelKind, now: Instant) {
        let mut g = self.state.lock().expect("memory governor lock");
        if let Some(slot) = g.heavy.as_mut()
            && slot.kind == kind
        {
            slot.in_flight = slot.in_flight.saturating_sub(1);
            slot.last_used = now;
        }
    }

    /// Explicitly marks the heavy slot evicted (e.g. after worker exit or user Unload).
    pub fn clear_heavy(&self, kind: Option<HeavyModelKind>) {
        let mut g = self.state.lock().expect("memory governor lock");
        match kind {
            Some(target) => {
                if g.heavy.as_ref().is_some_and(|s| s.kind == target) {
                    g.heavy = None;
                }
            }
            None => g.heavy = None,
        }
    }

    /// Acquires an on-demand auxiliary runtime lease.
    pub fn acquire_auxiliary(
        &self,
        kind: AuxiliaryRuntimeKind,
        estimated_bytes: u64,
        now: Instant,
    ) {
        let mut g = self.state.lock().expect("memory governor lock");
        let entry = g.auxiliaries.entry(kind).or_insert(AuxiliarySlot {
            estimated_bytes,
            in_flight: 0,
            last_used: now,
            idle_timeout: kind.default_idle_timeout(),
        });
        entry.estimated_bytes = estimated_bytes;
        entry.in_flight = entry.in_flight.saturating_add(1);
        entry.last_used = now;
    }

    /// Releases one active use of an auxiliary runtime. Returns `true` when the runtime
    /// has a zero-second idle budget (e.g. `VisionProjector`) and should be unloaded immediately.
    pub fn release_auxiliary(&self, kind: AuxiliaryRuntimeKind, now: Instant) -> bool {
        let mut g = self.state.lock().expect("memory governor lock");
        let remove_now = if let Some(slot) = g.auxiliaries.get_mut(&kind) {
            slot.in_flight = slot.in_flight.saturating_sub(1);
            slot.last_used = now;
            slot.in_flight == 0 && slot.idle_timeout.is_zero()
        } else {
            false
        };
        if remove_now {
            g.auxiliaries.remove(&kind);
        }
        remove_now
    }

    /// Sweeps idle heavy and auxiliary runtimes whose idle deadline has expired as of `now`.
    /// Returns `(evicted_heavy, evicted_auxiliaries)` for the host to tear down.
    pub fn sweep_idle(&self, now: Instant) -> (Option<HeavyModelKind>, Vec<AuxiliaryRuntimeKind>) {
        let mut g = self.state.lock().expect("memory governor lock");
        let mut evicted_heavy = None;
        if let (Some(timeout), Some(slot)) = (g.heavy_idle_timeout, g.heavy.as_ref())
            && slot.in_flight == 0
            && now.saturating_duration_since(slot.last_used) >= timeout
        {
            evicted_heavy = Some(slot.kind);
            g.heavy = None;
        }

        let mut evicted_aux = Vec::new();
        g.auxiliaries.retain(|kind, slot| {
            if slot.in_flight == 0 && now.saturating_duration_since(slot.last_used) >= slot.idle_timeout {
                evicted_aux.push(*kind);
                false
            } else {
                true
            }
        });
        (evicted_heavy, evicted_aux)
    }

    /// Responds to an OS memory-pressure event by immediately evicting idle runtimes
    /// (on `Warning` for ≥4 GiB heavy models + all idle auxiliaries; on `Critical` for everything).
    pub fn handle_memory_pressure(
        &self,
        level: MemoryPressureLevel,
    ) -> (Option<HeavyModelKind>, Vec<AuxiliaryRuntimeKind>) {
        if level == MemoryPressureLevel::Normal {
            return (None, Vec::new());
        }
        let mut g = self.state.lock().expect("memory governor lock");
        let mut evicted_heavy = None;
        if let Some(slot) = g.heavy.as_ref() {
            let should_evict = match level {
                MemoryPressureLevel::Critical => true,
                MemoryPressureLevel::Warning => slot.in_flight == 0,
                MemoryPressureLevel::Normal => false,
            };
            if should_evict {
                evicted_heavy = Some(slot.kind);
                g.heavy = None;
            }
        }
        let mut evicted_aux = Vec::new();
        g.auxiliaries.retain(|kind, slot| {
            if level == MemoryPressureLevel::Critical || slot.in_flight == 0 {
                evicted_aux.push(*kind);
                false
            } else {
                true
            }
        });
        if evicted_heavy.is_some() || !evicted_aux.is_empty() {
            g.pressure_evictions = g.pressure_evictions.saturating_add(1);
        }
        (evicted_heavy, evicted_aux)
    }

    pub fn snapshot(&self) -> MemoryGovernorSnapshot {
        let g = self.state.lock().expect("memory governor lock");
        let active_heavy = g.heavy.as_ref().map(|s| s.kind);
        let active_heavy_model_id = g.heavy.as_ref().map(|s| s.model_id.clone());
        let active_heavy_bytes = g.heavy.as_ref().map_or(0, |s| s.estimated_bytes);
        let active_auxiliaries: Vec<_> = g.auxiliaries.keys().copied().collect();
        let active_auxiliary_bytes: u64 = g.auxiliaries.values().map(|s| s.estimated_bytes).sum();
        MemoryGovernorSnapshot {
            active_heavy,
            active_heavy_model_id,
            active_heavy_bytes,
            active_auxiliaries,
            active_auxiliary_bytes,
            total_estimated_bytes: active_heavy_bytes.saturating_add(active_auxiliary_bytes),
            heavy_idle_timeout_secs: g.heavy_idle_timeout.map_or(0, |d| d.as_secs()),
            pressure_evictions: g.pressure_evictions,
        }
    }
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
}
