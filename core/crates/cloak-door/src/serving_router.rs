//! `prime-rl`-inspired pure-Rust serving router for Cloak's local + mesh worker pool:
//! mutable [`WorkerPool`], keyed prefix-hash affinity LRU (never storing raw prompt text),
//! [`AdaptiveConcurrencyController`] reacting to memory/thermal/latency pressure, and
//! 3-state worker liveness/drain FSM (`Healthy -> Draining -> Evicted`).

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use cloak_core::MemoryPressureLevel;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum WorkerKind { LocalMlx, LocalLlama, ManagedMlxServe, ExternalMlxServe, ExternalOmlx, ExternalMlxExl3, CloakMeshPeer, DarkbloomIdle }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum WorkerState { Healthy, Draining, Evicted }

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub enum ThermalLevel { Nominal, Fair, Serious, Critical }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] #[serde(rename_all = "camelCase")]
pub struct WorkerDescriptor {
    pub id: String,
    pub kind: WorkerKind,
    pub endpoint: String,
    pub model_ids: Vec<String>,
    pub max_concurrency: usize,
    pub state: WorkerState,
}

#[derive(Debug, Clone)]
struct WorkerSlot { desc: WorkerDescriptor, in_flight: usize, cancelling: usize, last_heartbeat: Instant, consecutive_failures: u32 }
impl WorkerSlot {
    fn busy_count(&self) -> usize { self.in_flight.saturating_add(self.cancelling) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteSelection {
    pub worker_id: String,
    pub kind: WorkerKind,
    pub endpoint: String,
    pub affinity_hit: bool,
}

/// Computes a keyed SHA-256 prefix hash (`model_id || 0x00 || normalized_prefix`) without
/// storing raw prompt text in the affinity table.
pub fn prefix_affinity_key(model_id: &str, prompt_prefix: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"cloak-serving-prefix-v1\0");
    h.update(model_id.as_bytes());
    h.update([0]);
    h.update(prompt_prefix.trim().as_bytes());
    h.finalize().into()
}

/// Adaptive concurrency controller reacting to system memory pressure, thermal state,
/// interactive foreground priority, and EWMA latency.
#[derive(Debug, Clone)]
pub struct AdaptiveConcurrencyController {
    base_max: usize, current_limit: usize, ewma_latency_ms: f64, target_latency_ms: f64,
    memory_pressure: MemoryPressureLevel, thermal: ThermalLevel, foreground_interactive: bool,
}

impl AdaptiveConcurrencyController {
    pub fn new(base_max: usize, target_latency_ms: f64) -> Self {
        let base = base_max.max(1);
        Self {
            base_max: base,
            current_limit: base,
            ewma_latency_ms: 0.0,
            target_latency_ms: target_latency_ms.max(50.0),
            memory_pressure: MemoryPressureLevel::Normal,
            thermal: ThermalLevel::Nominal,
            foreground_interactive: false,
        }
    }
    pub fn update_signals(&mut self, memory: MemoryPressureLevel, thermal: ThermalLevel, foreground_interactive: bool) {
        self.memory_pressure = memory; self.thermal = thermal; self.foreground_interactive = foreground_interactive;
        self.recompute();
    }
    pub fn record_latency_ms(&mut self, latency_ms: f64) {
        let l = latency_ms.max(0.0);
        self.ewma_latency_ms = if self.ewma_latency_ms == 0.0 { l } else { 0.3 * l + 0.7 * self.ewma_latency_ms };
        self.recompute();
    }
    fn recompute(&mut self) {
        if self.memory_pressure == MemoryPressureLevel::Critical || self.thermal == ThermalLevel::Critical {
            self.current_limit = 0;
            return;
        }
        let mut lim = self.base_max;
        if self.memory_pressure == MemoryPressureLevel::Warning || self.thermal == ThermalLevel::Serious { lim = (lim / 2).max(1); }
        if self.ewma_latency_ms > self.target_latency_ms * 1.5 { lim = (lim.saturating_sub(1)).max(1); }
        self.current_limit = lim;
    }
    /// Returns effective concurrency cap for a worker kind (`DarkbloomIdle` drains to `0` on
    /// Warning/Critical pressure, Serious/Critical thermals, or active foreground chat).
    pub fn effective_limit(&self, kind: WorkerKind) -> usize {
        if kind == WorkerKind::DarkbloomIdle
            && (self.foreground_interactive
                || self.memory_pressure != MemoryPressureLevel::Normal
                || self.thermal >= ThermalLevel::Serious)
        {
            return 0;
        }
        self.current_limit
    }
    pub fn ewma_latency_ms(&self) -> f64 { self.ewma_latency_ms }
}

/// Pure-Rust serving router with prefix-hash affinity LRU and 3-state liveness/drain FSM.
pub struct ServingRouter {
    workers: HashMap<String, WorkerSlot>,
    affinity_lru: VecDeque<([u8; 32], String)>,
    affinity_cap: usize,
    heartbeat_timeout: Duration,
    pub concurrency: AdaptiveConcurrencyController,
}

impl ServingRouter {
    pub fn new(base_max_concurrency: usize, affinity_cap: usize, heartbeat_timeout: Duration) -> Self {
        Self {
            workers: HashMap::new(),
            affinity_lru: VecDeque::new(),
            affinity_cap: affinity_cap.max(8),
            heartbeat_timeout,
            concurrency: AdaptiveConcurrencyController::new(base_max_concurrency, 1_500.0),
        }
    }
    pub fn register_worker(&mut self, mut desc: WorkerDescriptor, now: Instant) {
        desc.state = WorkerState::Healthy;
        self.workers.insert(
            desc.id.clone(),
            WorkerSlot {
                desc,
                in_flight: 0,
                cancelling: 0,
                last_heartbeat: now,
                consecutive_failures: 0,
            },
        );
    }
    pub fn heartbeat(&mut self, worker_id: &str, now: Instant) -> bool {
        let Some(slot) = self.workers.get_mut(worker_id) else { return false };
        slot.last_heartbeat = now; slot.consecutive_failures = 0;
        if slot.desc.state == WorkerState::Evicted { slot.desc.state = WorkerState::Healthy; }
        true
    }
    pub fn begin_drain(&mut self, worker_id: &str) -> bool {
        let Some(slot) = self.workers.get_mut(worker_id) else { return false };
        if slot.desc.state == WorkerState::Healthy {
            slot.desc.state = if slot.busy_count() == 0 { WorkerState::Evicted } else { WorkerState::Draining };
            return true;
        }
        false
    }
    /// Transfers one active request into a cancelling-until-quiescent hold so capacity and
    /// `Draining -> Evicted` transitions wait for GPU compute quiescence (SM-10).
    pub fn begin_cancel_slot(&mut self, worker_id: &str) -> bool {
        let Some(slot) = self.workers.get_mut(worker_id) else { return false };
        if slot.in_flight == 0 { return false; }
        slot.in_flight -= 1;
        slot.cancelling = slot.cancelling.saturating_add(1);
        true
    }
    pub fn mark_quiescent_slot(&mut self, worker_id: &str, latency_ms: Option<f64>, succeeded: bool) {
        if let Some(ms) = latency_ms { self.concurrency.record_latency_ms(ms); }
        if let Some(slot) = self.workers.get_mut(worker_id) {
            slot.cancelling = slot.cancelling.saturating_sub(1);
            if succeeded { slot.consecutive_failures = 0; }
            if slot.desc.state == WorkerState::Draining && slot.busy_count() == 0 {
                slot.desc.state = WorkerState::Evicted;
            }
        }
    }
    pub fn sweep_liveness(&mut self, now: Instant) -> Vec<String> {
        let mut transitioned = Vec::new();
        for (id, slot) in &mut self.workers {
            if slot.desc.state == WorkerState::Healthy && now.duration_since(slot.last_heartbeat) > self.heartbeat_timeout {
                slot.desc.state = if slot.busy_count() == 0 { WorkerState::Evicted } else { WorkerState::Draining };
                transitioned.push(id.clone());
            } else if slot.desc.state == WorkerState::Draining && slot.busy_count() == 0 {
                slot.desc.state = WorkerState::Evicted;
                transitioned.push(id.clone());
            }
        }
        transitioned
    }
    pub fn worker_state(&self, worker_id: &str) -> Option<WorkerState> { self.workers.get(worker_id).map(|s| s.desc.state) }

    /// Acquires the best healthy worker for `(model_id, prefix_hash)` respecting adaptive concurrency.
    pub fn acquire(&mut self, model_id: &str, prefix_hash: Option<[u8; 32]>, now: Instant) -> Option<RouteSelection> {
        self.sweep_liveness(now);
        let eligible = |slot: &WorkerSlot, ctrl: &AdaptiveConcurrencyController| -> bool {
            let cap = slot.desc.max_concurrency.min(ctrl.effective_limit(slot.desc.kind));
            slot.desc.state == WorkerState::Healthy && cap > 0 && slot.busy_count() < cap
                && (slot.desc.model_ids.is_empty() || slot.desc.model_ids.iter().any(|m| m == model_id))
        };
        if let Some(key) = prefix_hash
            && let Some((_, wid)) = self.affinity_lru.iter().rev().find(|(k, _)| *k == key).cloned()
            && self.workers.get(&wid).is_some_and(|s| eligible(s, &self.concurrency))
        {
            let slot = self.workers.get_mut(&wid).unwrap();
            slot.in_flight += 1;
            return Some(RouteSelection { worker_id: wid, kind: slot.desc.kind, endpoint: slot.desc.endpoint.clone(), affinity_hit: true });
        }
        let chosen_id = self.workers.values().filter(|s| eligible(s, &self.concurrency))
            .min_by(|a, b| (a.busy_count(), a.desc.kind as u8, &a.desc.id).cmp(&(b.busy_count(), b.desc.kind as u8, &b.desc.id)))
            .map(|s| s.desc.id.clone())?;
        let slot = self.workers.get_mut(&chosen_id)?;
        slot.in_flight += 1;
        let sel = RouteSelection {
            worker_id: chosen_id.clone(),
            kind: slot.desc.kind,
            endpoint: slot.desc.endpoint.clone(),
            affinity_hit: false,
        };
        if let Some(key) = prefix_hash {
            self.affinity_lru.retain(|(k, _)| *k != key);
            self.affinity_lru.push_back((key, chosen_id));
            while self.affinity_lru.len() > self.affinity_cap { self.affinity_lru.pop_front(); }
        }
        Some(sel)
    }

    pub fn release(&mut self, worker_id: &str, latency_ms: Option<f64>, succeeded: bool) {
        if let Some(ms) = latency_ms { self.concurrency.record_latency_ms(ms); }
        if let Some(slot) = self.workers.get_mut(worker_id) {
            slot.in_flight = slot.in_flight.saturating_sub(1);
            if succeeded { slot.consecutive_failures = 0; } else {
                slot.consecutive_failures += 1;
                if slot.consecutive_failures >= 3 {
                    slot.desc.state = if slot.busy_count() == 0 {
                        WorkerState::Evicted
                    } else {
                        WorkerState::Draining
                    };
                }
            }
            if slot.desc.state == WorkerState::Draining && slot.busy_count() == 0 { slot.desc.state = WorkerState::Evicted; }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(id: &str, kind: WorkerKind) -> WorkerDescriptor {
        WorkerDescriptor { id: id.into(), kind, endpoint: format!("http://127.0.0.1:808{id}"), model_ids: vec!["qwen3".into()], max_concurrency: 2, state: WorkerState::Healthy }
    }

    #[test]
    fn prefix_affinity_adaptive_concurrency_and_three_state_liveness_fsm() {
        let t0 = Instant::now();
        let mut r = ServingRouter::new(2, 16, Duration::from_secs(10));
        r.register_worker(worker("1", WorkerKind::LocalMlx), t0);
        r.register_worker(worker("2", WorkerKind::LocalLlama), t0);
        r.register_worker(worker("3", WorkerKind::DarkbloomIdle), t0);

        let key = prefix_affinity_key("qwen3", "System: you are a coding assistant.");
        let first = r.acquire("qwen3", Some(key), t0).unwrap();
        assert!(!first.affinity_hit);
        r.release(&first.worker_id, Some(120.0), true);
        let second = r.acquire("qwen3", Some(key), t0).unwrap();
        assert!(second.affinity_hit && second.worker_id == first.worker_id);

        // Begin draining while in_flight == 1 -> Draining; releasing transitions to Evicted; heartbeat recovers Healthy.
        assert!(r.begin_drain(&second.worker_id));
        assert_eq!(r.worker_state(&second.worker_id), Some(WorkerState::Draining));
        r.release(&second.worker_id, Some(100.0), true);
        assert_eq!(r.worker_state(&second.worker_id), Some(WorkerState::Evicted));
        assert!(r.heartbeat(&second.worker_id, t0 + Duration::from_secs(1)));
        assert_eq!(r.worker_state(&second.worker_id), Some(WorkerState::Healthy));

        // Memory Warning + foreground interactive drains DarkbloomIdle to 0; Critical drains all to 0.
        r.concurrency.update_signals(MemoryPressureLevel::Warning, ThermalLevel::Nominal, true);
        assert_eq!(r.concurrency.effective_limit(WorkerKind::DarkbloomIdle), 0);
        assert_eq!(r.concurrency.effective_limit(WorkerKind::LocalMlx), 1);
        r.concurrency.update_signals(MemoryPressureLevel::Critical, ThermalLevel::Nominal, false);
        assert!(r.acquire("qwen3", None, t0 + Duration::from_secs(2)).is_none());

        // Heartbeat timeout evicts stale idle workers.
        r.concurrency.update_signals(MemoryPressureLevel::Normal, ThermalLevel::Nominal, false);
        let evicted = r.sweep_liveness(t0 + Duration::from_secs(30));
        assert!(!evicted.is_empty());
        assert_eq!(r.worker_state("2"), Some(WorkerState::Evicted));
    }
}
