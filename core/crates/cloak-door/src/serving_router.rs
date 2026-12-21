//! `prime-rl`-inspired pure-Rust serving router for Cloak's local + mesh worker pool:
//! mutable [`WorkerPool`], keyed prefix-hash affinity LRU (never storing raw prompt text),
//! [`AdaptiveConcurrencyController`] reacting to memory/thermal/latency pressure, and
//! 3-state worker liveness/drain FSM (`Healthy -> Draining -> Evicted`).

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use cloak_core::MemoryPressureLevel;
use hmac::{Hmac, Mac};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroize;

type HmacSha256 = Hmac<Sha256>;

pub const PREFIX_BLOCK_TOKENS: usize = 128;
pub const PREFIX_MIN_HIT_TOKENS: usize = 1024;
pub const ELEPHANT_PREFILL_THRESHOLD_TOKENS: usize = 200_000;
const PREFIX_BLOCK_APPROX_BYTES: usize = PREFIX_BLOCK_TOKENS * 4;
const PREFIX_MEDIA_MIN_CHARS: usize = 256;
const PENDING_PREFIX_TTL: Duration = Duration::from_secs(300);
const PENDING_PREFIX_CAP: usize = 1024;
const PREFIX_MEMORY_CAP: usize = 4096;
const DEFAULT_PREFILL_TOK_PER_SEC: f64 = 800.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerKind {
    LocalMlx,
    LocalLlama,
    ManagedMlxServe,
    ExternalMlxServe,
    ExternalOmlx,
    ExternalMlxExl3,
    CloakMeshPeer,
    DarkbloomIdle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerState {
    Healthy,
    Draining,
    Evicted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThermalLevel {
    Nominal,
    Fair,
    Serious,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerDescriptor {
    pub id: String,
    pub kind: WorkerKind,
    pub endpoint: String,
    pub model_ids: Vec<String>,
    pub max_concurrency: usize,
    pub state: WorkerState,
}

#[derive(Debug, Clone)]
struct WorkerSlot {
    desc: WorkerDescriptor,
    in_flight: usize,
    cancelling: usize,
    last_heartbeat: Instant,
    consecutive_failures: u32,
    in_flight_uncached_prefill_tokens: usize,
    active_elephants: usize,
    prefill_tok_per_sec: f64,
    prefill_leases: HashMap<u64, (usize, bool)>,
}
impl WorkerSlot {
    fn busy_count(&self) -> usize {
        self.in_flight.saturating_add(self.cancelling)
    }

    fn estimated_queue_ttft_ms(&self, additional_uncached: usize) -> u64 {
        let total = self
            .in_flight_uncached_prefill_tokens
            .saturating_add(additional_uncached) as f64;
        let rate = self.prefill_tok_per_sec.max(50.0);
        ((total / rate) * 1000.0)
            .round()
            .clamp(0.0, u64::MAX as f64) as u64
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteSelection {
    pub worker_id: String,
    pub kind: WorkerKind,
    pub endpoint: String,
    pub affinity_hit: bool,
}

/// Isolation boundary for prefix-block memory so two apps, workers, models, or tokenizers never
/// share prefix timing state or cache estimates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PrefixCacheScope {
    pub app_id: Uuid,
    pub worker_id_hash: u64,
    pub model_id_hash: u64,
    pub vocab_fingerprint: u64,
}

impl PrefixCacheScope {
    pub fn from_labels(app_id: Uuid, worker_id: &str, model_id: &str, vocab_fp: u64) -> Self {
        Self {
            app_id,
            worker_id_hash: stable_label_hash64(worker_id),
            model_id_hash: stable_label_hash64(model_id),
            vocab_fingerprint: vocab_fp,
        }
    }
}

fn stable_label_hash64(label: &str) -> u64 {
    let digest = Sha256::digest(label.as_bytes());
    u64::from_le_bytes(digest[..8].try_into().unwrap_or([0; 8]))
}

#[derive(Clone)]
struct PrefixHmacKey([u8; 32]);

impl PrefixHmacKey {
    fn random() -> Self {
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        Self(bytes)
    }
}

impl Drop for PrefixHmacKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

fn collapse_media_for_prefix(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(32_768));
    let mut rest = text;
    while let Some(pos) = rest.find("base64,") {
        let head_end = pos + "base64,".len();
        out.push_str(&rest[..head_end]);
        let after = &rest[head_end..];
        let payload_len = after
            .bytes()
            .take_while(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_')
            })
            .count();
        if payload_len >= PREFIX_MEDIA_MIN_CHARS {
            let digest = Sha256::digest(&after.as_bytes()[..payload_len]);
            for b in &digest[..16] {
                use std::fmt::Write as _;
                let _ = write!(out, "{b:02x}");
            }
        } else {
            out.push_str(&after[..payload_len]);
        }
        rest = &after[payload_len..];
    }
    out.push_str(rest);
    out
}

/// Computes chained 128-token HMAC-SHA256 prefix block hashes scoped to `(app, worker, model,
/// vocab)`. Never retains raw prompt text.
pub fn compute_prefix_block_hashes(
    key: &[u8; 32],
    scope: &PrefixCacheScope,
    prompt_text: &str,
) -> Vec<[u8; 32]> {
    let collapsed = collapse_media_for_prefix(prompt_text);
    let bytes = collapsed.as_bytes();
    let block_count = bytes.len() / PREFIX_BLOCK_APPROX_BYTES;
    if block_count == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(block_count.min(2048));
    let mut prev = [0u8; 32];
    for chunk in bytes.chunks_exact(PREFIX_BLOCK_APPROX_BYTES).take(2048) {
        let mut mac = HmacSha256::new_from_slice(key).expect("32-byte HMAC key");
        mac.update(b"cloak-prefix-block-v1\0");
        mac.update(scope.app_id.as_bytes());
        mac.update(&scope.worker_id_hash.to_le_bytes());
        mac.update(&scope.model_id_hash.to_le_bytes());
        mac.update(&scope.vocab_fingerprint.to_le_bytes());
        mac.update(&prev);
        mac.update(chunk);
        let next: [u8; 32] = mac.finalize().into_bytes().into();
        out.push(next);
        prev = next;
    }
    out
}

struct PendingPrefixEntry {
    hashes: Vec<[u8; 32]>,
    inserted_at: Instant,
}

/// Ephemeral in-memory prefix block tracker using an ephemeral 32-byte HMAC key zeroized on drop.
/// Pending requests are held separately and promoted into confirmed LRU only upon success.
pub struct PrefixBlockMemory {
    key: PrefixHmacKey,
    confirmed: HashMap<[u8; 32], Instant>,
    confirmed_order: VecDeque<[u8; 32]>,
    pending: HashMap<u64, PendingPrefixEntry>,
    pending_order: VecDeque<u64>,
    next_lease_id: u64,
}

impl Default for PrefixBlockMemory {
    fn default() -> Self {
        Self::new()
    }
}

impl PrefixBlockMemory {
    pub fn new() -> Self {
        Self {
            key: PrefixHmacKey::random(),
            confirmed: HashMap::new(),
            confirmed_order: VecDeque::new(),
            pending: HashMap::new(),
            pending_order: VecDeque::new(),
            next_lease_id: 1,
        }
    }

    fn sweep_pending(&mut self, now: Instant) {
        while let Some(&oldest_id) = self.pending_order.front() {
            let expired = self
                .pending
                .get(&oldest_id)
                .is_none_or(|e| now.duration_since(e.inserted_at) > PENDING_PREFIX_TTL);
            if expired {
                self.pending_order.pop_front();
                self.pending.remove(&oldest_id);
            } else {
                break;
            }
        }
    }

    fn count_hit_tokens(&self, hashes: &[[u8; 32]], now: Instant) -> usize {
        let mut matched_blocks = 0usize;
        for h in hashes {
            let in_confirmed = self.confirmed.contains_key(h);
            let in_pending = !in_confirmed
                && self.pending.values().any(|entry| {
                    now.duration_since(entry.inserted_at) <= PENDING_PREFIX_TTL
                        && entry.hashes.contains(h)
                });
            if in_confirmed || in_pending {
                matched_blocks += 1;
            } else {
                break;
            }
        }
        let tokens = matched_blocks.saturating_mul(PREFIX_BLOCK_TOKENS);
        if tokens >= PREFIX_MIN_HIT_TOKENS {
            tokens
        } else {
            0
        }
    }

    pub fn estimate_cached_tokens(
        &self,
        scope: &PrefixCacheScope,
        prompt_text: &str,
        now: Instant,
    ) -> usize {
        let hashes = compute_prefix_block_hashes(&self.key.0, scope, prompt_text);
        self.count_hit_tokens(&hashes, now)
    }

    /// Registers an in-flight request's prefix blocks as pending and returns `(lease_id,
    /// estimated_cached_tokens)`.
    pub fn register_pending(
        &mut self,
        scope: &PrefixCacheScope,
        prompt_text: &str,
        now: Instant,
    ) -> (u64, usize) {
        self.sweep_pending(now);
        let hashes = compute_prefix_block_hashes(&self.key.0, scope, prompt_text);
        let cached_tokens = self.count_hit_tokens(&hashes, now);
        let lease_id = self.next_lease_id;
        self.next_lease_id = self.next_lease_id.wrapping_add(1).max(1);
        if !hashes.is_empty() {
            self.pending.insert(
                lease_id,
                PendingPrefixEntry {
                    hashes,
                    inserted_at: now,
                },
            );
            self.pending_order.push_back(lease_id);
            while self.pending.len() > PENDING_PREFIX_CAP {
                if let Some(evict_id) = self.pending_order.pop_front() {
                    self.pending.remove(&evict_id);
                } else {
                    break;
                }
            }
        }
        (lease_id, cached_tokens)
    }

    pub fn commit_success(&mut self, lease_id: u64, now: Instant) {
        self.pending_order.retain(|&id| id != lease_id);
        let Some(entry) = self.pending.remove(&lease_id) else {
            return;
        };
        for h in entry.hashes {
            if self.confirmed.insert(h, now).is_none() {
                self.confirmed_order.push_back(h);
            }
        }
        while self.confirmed.len() > PREFIX_MEMORY_CAP {
            if let Some(oldest) = self.confirmed_order.pop_front() {
                self.confirmed.remove(&oldest);
            } else {
                break;
            }
        }
    }

    pub fn drop_pending(&mut self, lease_id: u64) {
        self.pending.remove(&lease_id);
        self.pending_order.retain(|&id| id != lease_id);
    }

    pub fn clear_all(&mut self) {
        self.confirmed.clear();
        self.confirmed_order.clear();
        self.pending.clear();
        self.pending_order.clear();
        self.key = PrefixHmacKey::random();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefillAcquisition {
    pub selection: RouteSelection,
    pub lease_id: u64,
    pub cached_prefix_tokens: usize,
    pub uncached_prefill_tokens: usize,
    pub estimated_queue_ttft_ms: u64,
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
    base_max: usize,
    current_limit: usize,
    ewma_latency_ms: f64,
    target_latency_ms: f64,
    memory_pressure: MemoryPressureLevel,
    thermal: ThermalLevel,
    foreground_interactive: bool,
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
    pub fn update_signals(
        &mut self,
        memory: MemoryPressureLevel,
        thermal: ThermalLevel,
        foreground_interactive: bool,
    ) {
        self.memory_pressure = memory;
        self.thermal = thermal;
        self.foreground_interactive = foreground_interactive;
        self.recompute();
    }
    pub fn record_latency_ms(&mut self, latency_ms: f64) {
        let l = latency_ms.max(0.0);
        self.ewma_latency_ms = if self.ewma_latency_ms == 0.0 {
            l
        } else {
            0.3 * l + 0.7 * self.ewma_latency_ms
        };
        self.recompute();
    }
    fn recompute(&mut self) {
        if self.memory_pressure == MemoryPressureLevel::Critical
            || self.thermal == ThermalLevel::Critical
        {
            self.current_limit = 0;
            return;
        }
        let mut lim = self.base_max;
        if self.memory_pressure == MemoryPressureLevel::Warning
            || self.thermal == ThermalLevel::Serious
        {
            lim = (lim / 2).max(1);
        }
        if self.ewma_latency_ms > self.target_latency_ms * 1.5 {
            lim = (lim.saturating_sub(1)).max(1);
        }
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
    pub fn ewma_latency_ms(&self) -> f64 {
        self.ewma_latency_ms
    }
}

/// Pure-Rust serving router with prefix-hash affinity LRU, block prefix memory, uncached prefill
/// leases, and 3-state liveness/drain FSM.
pub struct ServingRouter {
    workers: HashMap<String, WorkerSlot>,
    affinity_lru: VecDeque<([u8; 32], String)>,
    affinity_cap: usize,
    heartbeat_timeout: Duration,
    pub concurrency: AdaptiveConcurrencyController,
    pub prefix_memory: PrefixBlockMemory,
}

impl ServingRouter {
    pub fn new(
        base_max_concurrency: usize,
        affinity_cap: usize,
        heartbeat_timeout: Duration,
    ) -> Self {
        Self {
            workers: HashMap::new(),
            affinity_lru: VecDeque::new(),
            affinity_cap: affinity_cap.max(8),
            heartbeat_timeout,
            concurrency: AdaptiveConcurrencyController::new(base_max_concurrency, 1_500.0),
            prefix_memory: PrefixBlockMemory::new(),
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
                in_flight_uncached_prefill_tokens: 0,
                active_elephants: 0,
                prefill_tok_per_sec: DEFAULT_PREFILL_TOK_PER_SEC,
                prefill_leases: HashMap::new(),
            },
        );
    }
    pub fn heartbeat(&mut self, worker_id: &str, now: Instant) -> bool {
        let Some(slot) = self.workers.get_mut(worker_id) else {
            return false;
        };
        slot.last_heartbeat = now;
        slot.consecutive_failures = 0;
        if slot.desc.state == WorkerState::Evicted {
            slot.desc.state = WorkerState::Healthy;
        }
        true
    }
    pub fn begin_drain(&mut self, worker_id: &str) -> bool {
        let Some(slot) = self.workers.get_mut(worker_id) else {
            return false;
        };
        if slot.desc.state == WorkerState::Healthy {
            slot.desc.state = if slot.busy_count() == 0 {
                WorkerState::Evicted
            } else {
                WorkerState::Draining
            };
            return true;
        }
        false
    }
    /// Transfers one active request into a cancelling-until-quiescent hold so capacity and
    /// `Draining -> Evicted` transitions wait for GPU compute quiescence (SM-10).
    pub fn begin_cancel_slot(&mut self, worker_id: &str) -> bool {
        let Some(slot) = self.workers.get_mut(worker_id) else {
            return false;
        };
        if slot.in_flight == 0 {
            return false;
        }
        slot.in_flight -= 1;
        slot.cancelling = slot.cancelling.saturating_add(1);
        true
    }
    pub fn mark_quiescent_slot(
        &mut self,
        worker_id: &str,
        latency_ms: Option<f64>,
        succeeded: bool,
    ) {
        if let Some(ms) = latency_ms {
            self.concurrency.record_latency_ms(ms);
        }
        if let Some(slot) = self.workers.get_mut(worker_id) {
            slot.cancelling = slot.cancelling.saturating_sub(1);
            if succeeded {
                slot.consecutive_failures = 0;
            }
            if slot.desc.state == WorkerState::Draining && slot.busy_count() == 0 {
                slot.desc.state = WorkerState::Evicted;
            }
        }
    }
    pub fn sweep_liveness(&mut self, now: Instant) -> Vec<String> {
        let mut transitioned = Vec::new();
        for (id, slot) in &mut self.workers {
            if slot.desc.state == WorkerState::Healthy
                && now.duration_since(slot.last_heartbeat) > self.heartbeat_timeout
            {
                slot.desc.state = if slot.busy_count() == 0 {
                    WorkerState::Evicted
                } else {
                    WorkerState::Draining
                };
                transitioned.push(id.clone());
            } else if slot.desc.state == WorkerState::Draining && slot.busy_count() == 0 {
                slot.desc.state = WorkerState::Evicted;
                transitioned.push(id.clone());
            }
        }
        transitioned
    }
    pub fn worker_state(&self, worker_id: &str) -> Option<WorkerState> {
        self.workers.get(worker_id).map(|s| s.desc.state)
    }

    /// Acquires the best healthy worker for `(model_id, prefix_hash)` respecting adaptive concurrency.
    pub fn acquire(
        &mut self,
        model_id: &str,
        prefix_hash: Option<[u8; 32]>,
        now: Instant,
    ) -> Option<RouteSelection> {
        self.sweep_liveness(now);
        let eligible = |slot: &WorkerSlot, ctrl: &AdaptiveConcurrencyController| -> bool {
            let cap = slot
                .desc
                .max_concurrency
                .min(ctrl.effective_limit(slot.desc.kind));
            slot.desc.state == WorkerState::Healthy
                && cap > 0
                && slot.busy_count() < cap
                && (slot.desc.model_ids.is_empty()
                    || slot.desc.model_ids.iter().any(|m| m == model_id))
        };
        if let Some(key) = prefix_hash
            && let Some((_, wid)) = self
                .affinity_lru
                .iter()
                .rev()
                .find(|(k, _)| *k == key)
                .cloned()
            && self
                .workers
                .get(&wid)
                .is_some_and(|s| eligible(s, &self.concurrency))
        {
            let slot = self.workers.get_mut(&wid).unwrap();
            slot.in_flight += 1;
            return Some(RouteSelection {
                worker_id: wid,
                kind: slot.desc.kind,
                endpoint: slot.desc.endpoint.clone(),
                affinity_hit: true,
            });
        }
        let chosen_id = self
            .workers
            .values()
            .filter(|s| eligible(s, &self.concurrency))
            .min_by(|a, b| {
                (a.busy_count(), a.desc.kind as u8, &a.desc.id).cmp(&(
                    b.busy_count(),
                    b.desc.kind as u8,
                    &b.desc.id,
                ))
            })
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
            while self.affinity_lru.len() > self.affinity_cap {
                self.affinity_lru.pop_front();
            }
        }
        Some(sel)
    }

    pub fn release(&mut self, worker_id: &str, latency_ms: Option<f64>, succeeded: bool) {
        if let Some(ms) = latency_ms {
            self.concurrency.record_latency_ms(ms);
        }
        if let Some(slot) = self.workers.get_mut(worker_id) {
            slot.in_flight = slot.in_flight.saturating_sub(1);
            if succeeded {
                slot.consecutive_failures = 0;
            } else {
                slot.consecutive_failures += 1;
                if slot.consecutive_failures >= 3 {
                    slot.desc.state = if slot.busy_count() == 0 {
                        WorkerState::Evicted
                    } else {
                        WorkerState::Draining
                    };
                }
            }
            if slot.desc.state == WorkerState::Draining && slot.busy_count() == 0 {
                slot.desc.state = WorkerState::Evicted;
            }
        }
    }

    /// Acquires a worker while tracking uncached prefill queue tokens and pending prefix blocks.
    pub fn acquire_with_prefill(
        &mut self,
        model_id: &str,
        app_id: Uuid,
        vocab_fingerprint: u64,
        prompt_text: &str,
        est_prompt_tokens: usize,
        now: Instant,
    ) -> Option<PrefillAcquisition> {
        let key = prefix_affinity_key(model_id, prompt_text);
        let sel = self.acquire(model_id, Some(key), now)?;
        let scope =
            PrefixCacheScope::from_labels(app_id, &sel.worker_id, model_id, vocab_fingerprint);
        let (lease_id, cached_prefix_tokens) =
            self.prefix_memory
                .register_pending(&scope, prompt_text, now);
        let uncached = est_prompt_tokens.saturating_sub(cached_prefix_tokens);
        let is_elephant = uncached >= ELEPHANT_PREFILL_THRESHOLD_TOKENS;
        let est_ttft_ms = if let Some(slot) = self.workers.get_mut(&sel.worker_id) {
            let ttft = slot.estimated_queue_ttft_ms(uncached);
            slot.in_flight_uncached_prefill_tokens = slot
                .in_flight_uncached_prefill_tokens
                .saturating_add(uncached);
            if is_elephant {
                slot.active_elephants = slot.active_elephants.saturating_add(1);
            }
            slot.prefill_leases
                .insert(lease_id, (uncached, is_elephant));
            ttft
        } else {
            0
        };
        Some(PrefillAcquisition {
            selection: sel,
            lease_id,
            cached_prefix_tokens,
            uncached_prefill_tokens: uncached,
            estimated_queue_ttft_ms: est_ttft_ms,
        })
    }

    /// Releases the prefill queue budget as soon as the first generated token arrives.
    pub fn mark_first_token(&mut self, worker_id: &str, lease_id: u64) {
        if let Some(slot) = self.workers.get_mut(worker_id)
            && let Some((uncached, is_elephant)) = slot.prefill_leases.remove(&lease_id)
        {
            slot.in_flight_uncached_prefill_tokens = slot
                .in_flight_uncached_prefill_tokens
                .saturating_sub(uncached);
            if is_elephant {
                slot.active_elephants = slot.active_elephants.saturating_sub(1);
            }
        }
    }

    /// Completes or cancels a prefill-tracked request, promoting or dropping pending prefix blocks.
    pub fn finish_prefill_lease(
        &mut self,
        worker_id: &str,
        lease_id: u64,
        latency_ms: Option<f64>,
        succeeded: bool,
        now: Instant,
    ) {
        self.mark_first_token(worker_id, lease_id);
        if succeeded {
            self.prefix_memory.commit_success(lease_id, now);
        } else {
            self.prefix_memory.drop_pending(lease_id);
        }
        self.release(worker_id, latency_ms, succeeded);
    }

    pub fn estimated_queue_ttft_ms(&self, worker_id: &str, additional_uncached: usize) -> u64 {
        self.workers
            .get(worker_id)
            .map_or(0, |s| s.estimated_queue_ttft_ms(additional_uncached))
    }

    pub fn active_elephant_count(&self, worker_id: &str) -> usize {
        self.workers
            .get(worker_id)
            .map_or(0, |s| s.active_elephants)
    }

    pub fn clear_ephemeral_state(&mut self) {
        self.affinity_lru.clear();
        self.prefix_memory.clear_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(id: &str, kind: WorkerKind) -> WorkerDescriptor {
        WorkerDescriptor {
            id: id.into(),
            kind,
            endpoint: format!("http://127.0.0.1:808{id}"),
            model_ids: vec!["qwen3".into()],
            max_concurrency: 2,
            state: WorkerState::Healthy,
        }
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
        assert_eq!(
            r.worker_state(&second.worker_id),
            Some(WorkerState::Draining)
        );
        r.release(&second.worker_id, Some(100.0), true);
        assert_eq!(
            r.worker_state(&second.worker_id),
            Some(WorkerState::Evicted)
        );
        assert!(r.heartbeat(&second.worker_id, t0 + Duration::from_secs(1)));
        assert_eq!(
            r.worker_state(&second.worker_id),
            Some(WorkerState::Healthy)
        );

        // Memory Warning + foreground interactive drains DarkbloomIdle to 0; Critical drains all to 0.
        r.concurrency
            .update_signals(MemoryPressureLevel::Warning, ThermalLevel::Nominal, true);
        assert_eq!(r.concurrency.effective_limit(WorkerKind::DarkbloomIdle), 0);
        assert_eq!(r.concurrency.effective_limit(WorkerKind::LocalMlx), 1);
        r.concurrency
            .update_signals(MemoryPressureLevel::Critical, ThermalLevel::Nominal, false);
        assert!(
            r.acquire("qwen3", None, t0 + Duration::from_secs(2))
                .is_none()
        );

        // Heartbeat timeout evicts stale idle workers.
        r.concurrency
            .update_signals(MemoryPressureLevel::Normal, ThermalLevel::Nominal, false);
        let evicted = r.sweep_liveness(t0 + Duration::from_secs(30));
        assert!(!evicted.is_empty());
        assert_eq!(r.worker_state("2"), Some(WorkerState::Evicted));
    }
}
