//! Pure-Rust Antseed Colony (`antseed-worker-e2e/v3`) protocol engine, paid-channel verifier,
//! E2EE local-inference bridge, atomic plan persistence, payout link signing, and host probes.
//!
//! Decoupled from `tokio`, `cloak-door`, and `MemoryGovernor`: `cloak-desktop-service` remains
//! the sole owner of WebSocket connections, task supervision/cancellation, key loading, and
//! memory leases.

use std::collections::HashMap;
use std::path::Path;

use crate::antseed_mcp::{
    AntseedColonySessionRecord, AntseedDurableSettlement, record_antseed_colony_serving_event,
};
use crate::colony_crypto as cc;
use crate::colony_e2e::{
    self as ce, ColonyPaymentLedger, ColonyPlan, ColonyRequestGate, ColonyServicePrice,
    ColonyUsageCounts, ColonyWorkerKeys, NonChannelAdmission, NonChannelCheck, SealedColonyRequest,
};
use crate::colony_transport::{self as ct, ColonyPoolCodeVerdict, LocalInferenceResult};
use crate::storage::{
    make_owner_only_dir, read_bounded_regular_file_if_present, reject_symlink_path,
    write_owner_only_atomically,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

pub const DEFAULT_COLONY_LEASE_BYTES: u64 = 6 * 1024 * 1024 * 1024;
const MAX_PLAN_FILE_BYTES: u64 = 64 * 1024;
pub const BUSY_PHASES: &[&str] = &[
    "starting",
    "connecting",
    "waiting",
    "sharing",
    "paused",
    "retrying",
    "stopping",
    "stop_unconfirmed",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColonyRuntimeSnapshot {
    pub phase: String,
    pub plan: ColonyPlan,
    pub plan_ready: bool,
    pub worker_address: Option<String>,
    pub pool_seller: Option<String>,
    pub pool_code_verdict: String,
    pub pool_contract_verified: bool,
    pub linked_payout_wallet: Option<String>,
    pub share_bps: Option<u32>,
    pub metered_requests: u64,
    pub free_requests: u64,
    pub health_checks: u64,
    pub memory_lease_id: Option<u64>,
    pub memory_lease_bytes: Option<u64>,
    pub free_limit_needed: bool,
    pub external_colony_running: bool,
    pub host_on_battery: bool,
    pub host_high_thermal: bool,
    pub last_message: Option<String>,
    pub last_payout_code: Option<String>,
    pub pool_est_today_micro_usd: u64,
    pub pool_est_7d_micro_usd: u64,
    pub pool_est_total_micro_usd: u64,
}

/// Minimal text-frame sink implemented by the service's WebSocket sender.
pub trait ColonyFrameSink: Send + Sync {
    fn send_text(&self, text: String) -> Result<(), String>;
}

/// Synchronized access to [`ColonyProtocolState`] owned under the service's single mutex.
pub trait ColonyStateAccess: Send + Sync {
    fn data_dir(&self) -> &Path;
    fn with_proto<R>(&self, f: impl FnOnce(&mut ColonyProtocolState) -> R) -> R;
    fn with_proto_gen<R>(
        &self,
        gen_id: u64,
        f: impl FnOnce(&mut ColonyProtocolState) -> R,
    ) -> Option<R>;
}

/// Side effect requested from the service's async runtime after processing one WS text frame.
pub enum ColonyFrameAction {
    Continue,
    StopConnection,
    SpawnPoolVerdictCheck {
        rpcs: Vec<String>,
        seller: String,
        worker_address: String,
    },
    SpawnEncryptedRequest {
        id: String,
        frame: Value,
    },
    CancelRequest(String),
    Delivered(String),
    PersistLedger,
}

pub struct ColonyProtocolState {
    pub snap: ColonyRuntimeSnapshot,
    pub connection_gen: u64,
    pub user_paused: bool,
    pub pool_verdict: ColonyPoolCodeVerdict,
    pub prices: HashMap<String, ColonyServicePrice>,
    pub trusted_chain_id: Option<u64>,
    pub trusted_channels: Option<String>,
    pub gate: ColonyRequestGate,
    pub ledger: ColonyPaymentLedger,
}

macro_rules! set_if {
    ($($dst:expr => $src:expr;)+) => {
        $(if let Some(v) = $src { $dst = v; })+
    };
}

impl ColonyProtocolState {
    pub fn new(data_dir: &Path) -> Self {
        let plan = load_colony_plan_readonly(data_dir).unwrap_or_default();
        let ledger = ColonyPaymentLedger::open(Some(data_dir.join("antseed/colony-channels.json")));
        Self {
            snap: ColonyRuntimeSnapshot {
                phase: "idle".into(),
                plan,
                ..Default::default()
            },
            connection_gen: 0,
            user_paused: false,
            pool_verdict: ColonyPoolCodeVerdict::Checking,
            prices: HashMap::new(),
            trusted_chain_id: None,
            trusted_channels: None,
            gate: ColonyRequestGate::new(),
            ledger,
        }
    }

    pub fn is_busy(&self) -> bool {
        BUSY_PHASES.contains(&self.snap.phase.as_str())
    }

    pub fn reset_connection(&mut self, now: u64) {
        self.ledger.connection_ended(now);
        self.gate.reset();
    }

    pub fn clear_lease(&mut self, expected: Option<u64>) -> Option<u64> {
        let lid = expected.map_or(self.snap.memory_lease_id, |e| {
            (self.snap.memory_lease_id == Some(e)).then_some(e)
        })?;
        self.snap.memory_lease_id = None;
        self.snap.memory_lease_bytes = None;
        Some(lid)
    }

    pub fn begin_connect(
        &mut self,
        worker_address: String,
        lease_id: u64,
        lease_bytes: u64,
    ) -> u64 {
        self.connection_gen = self.connection_gen.saturating_add(1);
        self.user_paused = false;
        self.pool_verdict = ColonyPoolCodeVerdict::Checking;
        self.snap.phase = "connecting".into();
        self.snap.worker_address = Some(worker_address);
        self.snap.pool_seller = None;
        self.snap.share_bps = None;
        self.snap.memory_lease_id = Some(lease_id);
        self.snap.memory_lease_bytes = Some(lease_bytes);
        self.snap.free_limit_needed = false;
        self.snap.last_message = Some("Connecting to Antseed Colony pool (E2EE v3)…".into());
        self.connection_gen
    }

    pub fn snapshot(&self, probe_host: bool) -> ColonyRuntimeSnapshot {
        let (ext, batt, therm) = if probe_host {
            (
                detect_external_colony_running(),
                detect_host_on_battery(),
                detect_host_high_thermal(),
            )
        } else {
            (false, false, false)
        };
        let mut s = self.snap.clone();
        s.plan_ready = s.plan.is_pool_plan_ready();
        s.pool_code_verdict = self.pool_verdict.label().to_owned();
        s.pool_contract_verified = self.pool_verdict.is_verified();
        (
            s.external_colony_running,
            s.host_on_battery,
            s.host_high_thermal,
        ) = (ext, batt, therm);
        s
    }

    pub fn set_paused(&mut self, paused: bool) -> Result<(), String> {
        let (want, next, err) = if paused {
            (
                "sharing",
                "paused",
                "Colony worker is not currently sharing.",
            )
        } else {
            (
                "paused",
                "sharing",
                "Colony worker is not currently paused.",
            )
        };
        if self.snap.phase != want {
            return Err(err.into());
        }
        self.user_paused = paused;
        self.snap.phase = next.into();
        self.snap.last_message = Some(if paused {
            "Paused sharing (service withdrawn from pool).".into()
        } else {
            format!("Resumed sharing {}.", self.snap.plan.service)
        });
        Ok(())
    }

    pub fn build_ledger_records(
        &self,
    ) -> (Option<AntseedColonySessionRecord>, AntseedDurableSettlement) {
        let s = &self.snap;
        let now = Utc::now().to_rfc3339();
        let pool_label = if self.pool_verdict.is_verified() {
            "Base Colony Pool (Verified)".into()
        } else if s.plan.pool.trim().is_empty() {
            "Colony Pool".into()
        } else {
            ColonyPlan::normalized_pool_url(&s.plan.pool)
        };
        let sess = (!s.plan.service.trim().is_empty()).then(|| AntseedColonySessionRecord {
            service: s.plan.service.clone(),
            pool_label,
            model_id: s.plan.model_id.clone(),
            engine: "loopback-local".into(),
            phase: s.phase.clone(),
            e2ee_active: true,
            metered_requests: s.metered_requests,
            free_requests: s.free_requests,
            health_checks: s.health_checks,
            worker_share_bps: s.share_bps,
            memory_lease_bytes: s.memory_lease_bytes,
            updated_at: Some(now.clone()),
        });
        let st = AntseedDurableSettlement {
            settled_claimable_micro_usd: 0,
            pending_channel_micro_usd: self.ledger.pending_owed_micro_usd(),
            pool_est_today_micro_usd: s.pool_est_today_micro_usd,
            pool_est_7d_micro_usd: s.pool_est_7d_micro_usd,
            pool_est_total_micro_usd: s.pool_est_total_micro_usd,
            chain_id: self
                .trusted_chain_id
                .unwrap_or_else(|| s.plan.chain.default_chain_id()),
            pool_contract_verified: self.pool_verdict.is_verified(),
            linked_payout_wallet: s.linked_payout_wallet.clone(),
            worker_address: s.worker_address.clone(),
            last_report_at: Some(now),
        };
        (sess, st)
    }
}

pub fn save_plan_checked<C: ColonyStateAccess>(
    state: &C,
    plan: ColonyPlan,
) -> Result<ColonyPlan, String> {
    if let Some(err) = plan.pool_plan_problem() {
        return Err(err);
    }
    save_colony_plan_atomic(state.data_dir(), &plan)?;
    state.with_proto(|p| {
        p.snap.plan = plan.clone();
        p.snap.free_limit_needed = false;
    });
    Ok(plan)
}

pub fn import_join_text_into<C: ColonyStateAccess>(
    state: &C,
    raw: &str,
) -> Result<ColonyPlan, String> {
    let imp = ce::parse_join_command(raw)?;
    let mut plan = state.with_proto(|p| p.snap.plan.clone());
    set_if! {
        plan.pool => imp.pool;
        plan.service => imp.service;
        plan.pin => imp.pin;
        plan.custom_rpc => imp.rpc_url;
        plan.channels_override => imp.channels_override;
        plan.chain => imp.chain;
        plan.free_per_hour => imp.free_per_hour;
    }
    save_colony_plan_atomic(state.data_dir(), &plan)?;
    state.with_proto(|p| {
        p.snap.plan = plan.clone();
        let svc = if plan.service.is_empty() {
            "pool"
        } else {
            &plan.service
        };
        p.snap.last_message = Some(format!("Imported Colony join plan for {svc}."));
    });
    Ok(plan)
}

pub fn check_host_start_prereqs(os_name: &str) -> Result<(), String> {
    if os_name != "macos" {
        return Err(concat!(
            "Built-in Colony serving is currently active on macOS; Windows and Linux ",
            "serving remain gated pending OS sandbox confinement and drain-stop."
        )
        .into());
    }
    if detect_external_colony_running() {
        return Err(
            "Quit the standalone Antseed Colony app before starting Cloak’s built-in worker."
                .into(),
        );
    }
    if detect_host_high_thermal() {
        return Err(
            "Device thermal pressure is high; wait for cooling before starting Colony compute."
                .into(),
        );
    }
    Ok(())
}

pub async fn probe_local_model_ready(plan: &ColonyPlan) -> Result<(), String> {
    plan.validate()?;
    let models = ct::probe_loopback_models(&plan.local_base_url)
        .await
        .map_err(|e| format!("Local model server check failed: {e}"))?;
    if !models.is_empty() && !models.iter().any(|m| m == plan.model_id.trim()) {
        return Err(format!(
            "Selected model '{}' is not served by {} (found: {}).",
            plan.model_id,
            plan.local_base_url,
            models.join(", ")
        ));
    }
    Ok(())
}

pub fn prepare_payout_link<C: ColonyStateAccess>(
    state: &C,
    payout_wallet: &str,
) -> Result<(String, String, ColonyPlan), String> {
    let wallet = payout_wallet.trim();
    if !ce::is_valid_evm_address(wallet) {
        return Err("Enter a valid non-zero 0x Base payout wallet address.".into());
    }
    let (pool_seller, verified, plan) = state.with_proto(|p| {
        (
            p.snap.pool_seller.clone(),
            p.pool_verdict.is_verified(),
            p.snap.plan.clone(),
        )
    });
    let Some(pool) = pool_seller.filter(|_| verified) else {
        return Err(
            "Payout links require joining a pool with a verified AntseedColonyPool contract."
                .into(),
        );
    };
    Ok((wallet.to_owned(), pool, plan))
}

pub async fn complete_payout_link_async<C: ColonyStateAccess>(
    state: &C,
    keys: &ColonyWorkerKeys,
    wallet: &str,
    pool: &str,
    plan: &ColonyPlan,
) -> Result<String, String> {
    let rpcs = plan.resolved_rpcs();
    let chain_id = ct::rpc_chain_id(&rpcs).await?;
    let nonce = ct::rpc_payout_nonce(&rpcs, &keys.address, pool).await?;
    let signed = cc::sign_payout_authorization(&cc::PayoutAuthSignRequest {
        private_key_hex: keys.eth_private_key_hex().to_owned(),
        chain_id,
        pool: pool.to_owned(),
        worker: keys.address.clone(),
        payout: wallet.to_owned(),
        nonce,
        deadline: ce::unix_now_secs().saturating_add(3600),
    })
    .map_err(|e| e.to_string())?;
    state.with_proto(|p| {
        p.snap.last_payout_code = Some(signed.code.clone());
        p.snap.linked_payout_wallet = Some(wallet.to_owned());
    });
    persist_ledger_snapshot(state, 0, 0);
    Ok(signed.code)
}

pub async fn check_pool_verdict_and_payout(
    rpcs: &[String],
    seller: &str,
    worker_address: &str,
) -> (ColonyPoolCodeVerdict, Option<String>) {
    let verdict = ct::rpc_pool_code_verdict(rpcs, seller).await;
    let payout = if verdict.is_verified() {
        ct::rpc_payout_of(rpcs, worker_address, seller)
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    (verdict, payout)
}

pub fn persist_ledger_snapshot<C: ColonyStateAccess>(state: &C, reqs_delta: u32, mins_delta: u32) {
    let (sess, settlement) = state.with_proto(|p| p.build_ledger_records());
    let _ = record_antseed_colony_serving_event(
        state.data_dir(),
        sess,
        reqs_delta,
        mins_delta,
        Some(settlement),
        Utc::now(),
    );
}

fn jstr<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn jstr_vec(v: &Value, k: &str) -> Vec<String> {
    v.get(k)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub fn send_val<S: ColonyFrameSink>(sink: &S, val: Value) -> Result<(), String> {
    sink.send_text(val.to_string())
}

fn attach_pin(payload: &mut Value, plan: &ColonyPlan, paused: bool) {
    if !paused && !plan.pin.trim().is_empty() {
        payload["models"] = json!({ plan.service.clone(): plan.pin.trim() });
    }
}

fn service_list(plan: &ColonyPlan, paused: bool) -> Vec<&str> {
    (!paused).then_some(plan.service.as_str()).into_iter().collect()
}

pub fn send_services<S: ColonyFrameSink>(sink: &S, plan: &ColonyPlan, paused: bool) {
    let mut payload = json!({ "t": "services", "services": service_list(plan, paused) });
    attach_pin(&mut payload, plan, paused);
    let _ = send_val(sink, payload);
}

pub fn send_withdraw_services<S: ColonyFrameSink>(sink: &S) {
    let _ = send_val(sink, json!({ "t": "services", "services": [] }));
}

pub fn send_stats_req<S: ColonyFrameSink>(sink: &S) {
    let _ = send_val(sink, json!({ "t": "stats-request", "id": Uuid::new_v4().to_string() }));
}

struct RespOut<'a, S: ColonyFrameSink>(&'a S, &'a str);

impl<S: ColonyFrameSink> RespOut<'_, S> {
    fn error(&self, msg: &str) {
        let _ = send_val(self.0, json!({ "t": "response-error", "id": self.1, "message": msg }));
    }

    fn start(&self, status: u16, ct: &str) -> Result<(), String> {
        send_val(
            self.0,
            json!({ "t": "response-start", "id": self.1, "status": status, "headers": { "content-type": ct } }),
        )
    }

    fn chunk(&self, bytes: &[u8]) -> Result<(), String> {
        send_val(
            self.0,
            json!({ "t": "response-chunk", "id": self.1, "data": ct::encode_base64_std(bytes) }),
        )
    }

    fn end(&self) -> Result<(), String> {
        send_val(self.0, json!({ "t": "response-end", "id": self.1 }))
    }

    fn buffered(&self, status: u16, sealed: &[u8], started: &mut bool) -> bool {
        if self.start(status, "application/json").is_err() {
            return false;
        }
        *started = true;
        for ch in ce::chunk_response_frames(sealed, self.1) {
            if self.0.send_text(ch.to_string()).is_err() {
                return false;
            }
        }
        self.end().is_ok()
    }
}

fn build_hello_frame(
    plan: &ColonyPlan,
    keys: &ColonyWorkerKeys,
    pool: &str,
    nonce: &str,
    seller: &str,
    paused: bool,
) -> Option<Value> {
    let exp = ce::unix_now_secs().saturating_add(24 * 3600);
    let pk = keys.eth_private_key_hex();
    let auth_sig = cc::personal_sign_utf8(pk, &ce::worker_auth_message(pool, nonce)).ok()?;
    let cert_msg = ce::key_certificate_message(
        seller,
        &keys.encryption_key_hex(),
        exp,
        &keys.attestation_key_hex(),
    );
    let cert_sig = cc::personal_sign_utf8(pk, &cert_msg).ok()?;
    let att = ce::build_signed_attestation(keys, nonce, ce::unix_now_secs()).ok()?;
    let mut hello = json!({
        "t": "hello", "address": keys.address, "signature": auth_sig, "services": service_list(plan, paused),
        "maxConcurrency": ColonyRequestGate::MAX_CONCURRENCY, "serveFree": plan.free_per_hour > 0,
        "encryption": {
            "key": keys.encryption_key_hex(), "expires": exp,
            "certificate": cert_sig, "attestationKey": keys.attestation_key_hex(),
        },
        "attestation": att, "agent": "regents-cloak/0.12",
    });
    attach_pin(&mut hello, plan, paused);
    Some(hello)
}

const PROOF_GATE_MSG: &str = concat!(
    "Pool requires Apple device attestation or a verified hardened engine, which Cloak's ",
    "external loopback worker does not provide. Colony stopped and released its memory lease."
);
const PROOF_GATE_TERMS: &[&str] = &[
    "attest", "proof", "hardened", "mda", "apple device", "sealed spark", "tpm",
    "shortlist", "unverified", "not proven", "not_proven", "policy violation", "(1008",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProofCheck {
    WelcomeAccepted,
    Strict,
}

fn fail_colony_state<C: ColonyStateAccess>(
    state: &C,
    gen_id: u64,
    msg: String,
) -> ColonyFrameAction {
    state.with_proto_gen(gen_id, |p| {
        p.snap.phase = "failed".into();
        p.snap.last_message = Some(msg);
    });
    ColonyFrameAction::StopConnection
}

pub fn colony_proof_rejection_message(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    PROOF_GATE_TERMS
        .iter()
        .any(|k| lower.contains(k))
        .then(|| PROOF_GATE_MSG.to_owned())
}

fn frame_proof_rejection(frame: &Value, mode: ProofCheck) -> Option<String> {
    let strict = mode == ProofCheck::Strict;
    if ["proofError", "attestationError"]
        .iter()
        .any(|k| jstr(frame, k).is_some())
    {
        return Some(PROOF_GATE_MSG.to_owned());
    }
    let text_keys: &[&str] = if strict { &["reason", "message", "error"] } else { &["reason", "error"] };
    if let Some(msg) = text_keys
        .iter()
        .find_map(|k| jstr(frame, k).and_then(colony_proof_rejection_message))
    {
        return Some(msg);
    }
    let flag_keys: &[&str] = if strict {
        &["proven", "admitted", "shortlisted", "attested", "proofValid", "attestationValid", "ok"]
    } else {
        &["admitted", "shortlisted"]
    };
    let bad_flag = flag_keys
        .iter()
        .any(|k| frame.get(*k).and_then(Value::as_bool) == Some(false))
        || (frame.get("proofRequired").and_then(Value::as_bool) == Some(true)
            && frame.get("proven").and_then(Value::as_bool) != Some(true));
    let status_keys: &[&str] = if strict {
        &["proofStatus", "attestationStatus", "status"]
    } else {
        &["proofStatus", "attestationStatus"]
    };
    let bad_status = status_keys.iter().any(|k| {
        jstr(frame, k).is_some_and(|s| match s.to_ascii_lowercase().as_str() {
            "rejected" | "failed" | "denied" | "ineligible" => true,
            "unverified" => strict,
            _ => false,
        })
    });
    (bad_flag || bad_status).then(|| PROOF_GATE_MSG.to_owned())
}

pub fn handle_colony_ws_closed<C: ColonyStateAccess>(state: &C, gen_id: u64, why: &str) -> bool {
    if let Some(msg) = colony_proof_rejection_message(why) {
        let _ = fail_colony_state(state, gen_id, msg);
        return true;
    }
    state.with_proto_gen(gen_id, |p| {
        p.snap.last_message = Some(format!("Pool disconnected ({why}). Retrying…"));
    });
    false
}

pub fn process_colony_frame<C: ColonyStateAccess, S: ColonyFrameSink>(
    state: &C,
    plan: &ColonyPlan,
    keys: &ColonyWorkerKeys,
    sink: &S,
    gen_id: u64,
    text: &str,
) -> ColonyFrameAction {
    let Ok(frame) = serde_json::from_str::<Value>(text) else {
        return ColonyFrameAction::Continue;
    };
    let Some(t) = jstr(&frame, "t") else {
        return ColonyFrameAction::Continue;
    };
    match t {
        "challenge" => {
            let (Some(pool), Some(nonce), Some(seller)) = (
                jstr(&frame, "pool"),
                jstr(&frame, "nonce"),
                jstr(&frame, "seller"),
            ) else {
                return ColonyFrameAction::Continue;
            };
            let Some(paused) = state.with_proto_gen(gen_id, |p| {
                p.snap.pool_seller = Some(seller.to_owned());
                p.pool_verdict = ColonyPoolCodeVerdict::Checking;
                p.user_paused
            }) else {
                return ColonyFrameAction::StopConnection;
            };
            let Some(hello) = build_hello_frame(plan, keys, pool, nonce, seller, paused) else {
                return ColonyFrameAction::StopConnection;
            };
            let _ = send_val(sink, hello);
            ColonyFrameAction::SpawnPoolVerdictCheck {
                rpcs: plan.resolved_rpcs(),
                seller: seller.to_owned(),
                worker_address: keys.address.clone(),
            }
        }
        "welcome" => {
            let (acc, rej) = (jstr_vec(&frame, "accepted"), jstr_vec(&frame, "rejected"));
            let bps = frame
                .get("workerShareBps")
                .and_then(Value::as_u64)
                .map(|v| v.min(10_000) as u32);
            let prices: HashMap<_, _> = frame
                .get("prices")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| ColonyServicePrice::parse(v).map(|p| (k.clone(), p)))
                .collect();
            let free_pool = prices
                .get(&plan.service)
                .is_some_and(|p| !p.is_chargeable());
            let refused = rej.iter().any(|r| r == &plan.service)
                || (!acc.is_empty() && !acc.iter().any(|a| a == &plan.service))
                || (frame.get("accepted").is_some() && acc.is_empty());
            let ok = state.with_proto_gen(gen_id, |p| {
                p.prices = prices;
                let effective_refused = !p.user_paused && refused;
                let mode = if effective_refused {
                    ProofCheck::Strict
                } else {
                    ProofCheck::WelcomeAccepted
                };
                let proof_err = frame_proof_rejection(&frame, mode);
                if effective_refused || proof_err.is_some() {
                    p.snap.phase = "failed".into();
                    p.snap.last_message = Some(proof_err.unwrap_or_else(|| {
                        format!(
                            "Pool declined {}. Confirm service name, model pin, and free request limit.",
                            plan.service
                        )
                    }));
                    return false;
                }
                p.snap.share_bps = bps;
                p.snap.phase = if p.user_paused { "paused" } else { "sharing" }.into();
                p.snap.free_limit_needed = free_pool && plan.free_per_hour == 0;
                p.snap.last_message = Some(if p.snap.free_limit_needed {
                    concat!(
                        "Free pool detected while Free requests/hr is 0. ",
                        "Raise Free requests/hr above 0 and restart."
                    )
                    .into()
                } else {
                    "Serving Colony over P-256 E2EE v3.".into()
                });
                true
            });
            if ok != Some(true) {
                return ColonyFrameAction::StopConnection;
            }
            send_stats_req(sink);
            ColonyFrameAction::PersistLedger
        }
        "request" => {
            let Some(id) = jstr(&frame, "id").map(str::to_owned) else {
                return ColonyFrameAction::Continue;
            };
            let Some(reserve_err) = state.with_proto_gen(gen_id, |p| {
                if p.snap.phase != "sharing" || p.user_paused {
                    Some("Worker is paused or not sharing".to_owned())
                } else if p.ledger.awaiting_delivery(&id) {
                    Some("Duplicate request id".to_owned())
                } else {
                    p.gate.reserve(&id).err()
                }
            }) else {
                return ColonyFrameAction::StopConnection;
            };
            if let Some(msg) = reserve_err {
                RespOut(sink, &id).error(&msg);
                return ColonyFrameAction::Continue;
            }
            ColonyFrameAction::SpawnEncryptedRequest { id, frame }
        }
        "attest" => {
            if let Some(n) = jstr(&frame, "nonce")
                && let Ok(att) = ce::build_signed_attestation(keys, n, ce::unix_now_secs())
            {
                let _ = send_val(sink, json!({ "t": "attestation", "attestation": att }));
            }
            ColonyFrameAction::Continue
        }
        "cancel" => jstr(&frame, "id").map_or(ColonyFrameAction::Continue, |id| {
            ColonyFrameAction::CancelRequest(id.to_owned())
        }),
        "delivered" => jstr(&frame, "id").map_or(ColonyFrameAction::Continue, |id| {
            ColonyFrameAction::Delivered(id.to_owned())
        }),
        "stats" => {
            if let Some(raw) = frame.get("stats").and_then(Value::as_object) {
                let u = |k| {
                    raw.get(k).and_then(|v| {
                        v.as_u64()
                            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                    })
                };
                if let (Some(d), Some(w), Some(tot)) =
                    (u("earnedToday"), u("earnedLast7Days"), u("earnedTotal"))
                {
                    state.with_proto_gen(gen_id, |p| {
                        (
                            p.snap.pool_est_today_micro_usd,
                            p.snap.pool_est_7d_micro_usd,
                            p.snap.pool_est_total_micro_usd,
                        ) = (d, w, tot);
                    });
                    return ColonyFrameAction::PersistLedger;
                }
            }
            ColonyFrameAction::Continue
        }
        "proof-result" | "attestation-result" | "attest-result" => {
            frame_proof_rejection(&frame, ProofCheck::Strict)
                .map_or(ColonyFrameAction::Continue, |msg| fail_colony_state(state, gen_id, msg))
        }
        "rejected" => {
            let out = frame_proof_rejection(&frame, ProofCheck::Strict).unwrap_or_else(|| {
                jstr(&frame, "reason")
                    .or_else(|| jstr(&frame, "message"))
                    .map_or_else(
                        || PROOF_GATE_MSG.to_owned(),
                        |r| format!("Pool rejected worker: {r}"),
                    )
            });
            fail_colony_state(state, gen_id, out)
        }
        "error" => {
            let msg = jstr(&frame, "message")
                .or_else(|| jstr(&frame, "reason"))
                .unwrap_or("Pool reported an error.");
            let out = colony_proof_rejection_message(msg)
                .unwrap_or_else(|| format!("Pool error: {msg}"));
            fail_colony_state(state, gen_id, out)
        }
        _ => ColonyFrameAction::Continue,
    }
}

type ReqResult<T> = Result<T, Option<String>>;

fn reply_err(msg: impl Into<String>) -> Option<String> {
    Some(msg.into())
}

struct ChannelGuard<'a, C: ColonyStateAccess> {
    state: &'a C,
    gen_id: u64,
    owed: Option<(String, ColonyServicePrice)>,
    started: bool,
}

impl<C: ColonyStateAccess> Drop for ChannelGuard<'_, C> {
    fn drop(&mut self) {
        if let Some((ch, _)) = self.owed.take() {
            self.state.with_proto_gen(self.gen_id, |p| {
                if self.started {
                    p.ledger.interrupted(&ch, ce::unix_now_secs());
                } else {
                    p.ledger.released(&ch);
                }
            });
        }
    }
}

async fn verify_paid_channel<C: ColonyStateAccess>(
    state: &C,
    plan: &ColonyPlan,
    keys: &ColonyWorkerKeys,
    gen_id: u64,
    sealed: &SealedColonyRequest,
    now_unix: u64,
) -> ReqResult<(String, ColonyServicePrice)> {
    let (Some(ch), Some(buyer), Some(binding), Some(exp)) = (
        sealed.channel.clone(),
        sealed.buyer.clone(),
        sealed.binding_hex.clone(),
        sealed.expires,
    ) else {
        return Err(reply_err(
            "Missing channel or buyer signature for paid request",
        ));
    };
    let (price, pool_seller, verdict, cached_cid, cached_ch) = state.with_proto(|p| {
        (
            p.prices.get(&sealed.model).copied(),
            p.snap.pool_seller.clone(),
            p.pool_verdict.clone(),
            p.trusted_chain_id,
            p.trusted_channels.clone(),
        )
    });
    let (Some(price), Some(pool_seller)) = (price.filter(|p| p.is_chargeable()), pool_seller)
    else {
        return Err(reply_err("Missing price or pool seller for paid request"));
    };
    let rpcs = plan.resolved_rpcs();
    let (cid, ch_addr) = match (cached_cid, cached_ch) {
        (Some(c), Some(a)) => (c, a),
        _ => {
            let c = ct::rpc_chain_id(&rpcs)
                .await
                .map_err(|_| reply_err("On-chain RPC chainId check failed"))?;
            let explicit =
                !plan.custom_rpc.trim().is_empty() && !plan.channels_override.trim().is_empty();
            if !explicit && c != plan.chain.default_chain_id() {
                return Err(reply_err(
                    "RPC chain ID does not match selected Colony network",
                ));
            }
            let a = ce::trusted_channels_for_chain(c, Some(&plan.channels_override))
                .ok_or_else(|| reply_err("No trusted AntseedChannels contract for chain"))?;
            state.with_proto(|p| {
                (p.trusted_chain_id, p.trusted_channels) = (Some(c), Some(a.clone()));
            });
            (c, a)
        }
    };
    let st = ct::rpc_channel_state(&rpcs, &ch, &buyer, &pool_seller, &ch_addr)
        .await
        .map_err(|e| reply_err(format!("On-chain channel check failed: {e}")))?;
    if st.closed {
        state.with_proto(|p| p.ledger.mark_closed(&ch));
    }
    if st.belongs != Some(true) {
        return Err(reply_err("Channel does not belong to this buyer and pool"));
    }
    let (mut attributed, mut cumulative) = (0u64, 0u64);
    if let Some(ref pay) = sealed.payment
        && let Ok(ver) = cc::verify_spending_auth(&cc::SpendingAuthVerifyRequest {
            channel_hex: ch.clone(),
            cumulative_amount: pay.cumulative_amount.clone(),
            metadata_hex: pay.metadata_hex.clone(),
            signature_hex: pay.signature_hex.clone(),
            buyer: buyer.clone(),
            worker: keys.address.clone(),
            deposit: st.deposit,
            chain_id: cid,
            channels_address: ch_addr.clone(),
        })
    {
        (attributed, cumulative) = (ver.attributed, ver.cumulative);
    }
    let mut credited = 0u64;
    match verdict {
        ColonyPoolCodeVerdict::Verified => {
            if let Ok(Some(cr)) = ct::rpc_pool_credit(&rpcs, &ch, &keys.address, &pool_seller).await
            {
                if !cr
                    .channels
                    .as_deref()
                    .is_some_and(|c| c.eq_ignore_ascii_case(&ch_addr))
                {
                    return Err(reply_err("Pool settles on a different Channels contract"));
                }
                state.with_proto(|p| p.ledger.reconcile(&ch, cr.settled, cr.credited, cr.held));
                attributed = ColonyPaymentLedger::redeemable(
                    attributed,
                    cumulative,
                    cr.settled,
                    cr.credited,
                    cr.held,
                );
                credited = cr.credited;
            }
        }
        ColonyPoolCodeVerdict::NoContract => {}
        ColonyPoolCodeVerdict::Unverified(_) => attributed = 0,
        ColonyPoolCodeVerdict::Checking | ColonyPoolCodeVerdict::Unreadable => {
            return Err(reply_err(
                "Could not verify pool contract yet; retry shortly",
            ));
        }
    }
    state.with_proto(|p| {
        if p.connection_gen != gen_id || p.snap.phase != "sharing" {
            return Err(None);
        }
        p.ledger
            .admit(&ch, attributed, cumulative, credited, now_unix)
            .map_err(reply_err)?;
        if let Err(dup) = p.gate.claim_once(&binding, exp, now_unix) {
            p.ledger.released(&ch);
            return Err(reply_err(dup));
        }
        Ok((ch, price))
    })
}

pub async fn handle_encrypted_request<C: ColonyStateAccess, S: ColonyFrameSink>(
    state: &C,
    plan: &ColonyPlan,
    keys: &ColonyWorkerKeys,
    sink: &S,
    gen_id: u64,
    id: &str,
    frame: Value,
) {
    if let Err(Some(msg)) = run_encrypted_request(state, plan, keys, sink, gen_id, id, frame).await
    {
        RespOut(sink, id).error(&msg);
    }
}

async fn run_encrypted_request<C: ColonyStateAccess, S: ColonyFrameSink>(
    state: &C,
    plan: &ColonyPlan,
    keys: &ColonyWorkerKeys,
    sink: &S,
    gen_id: u64,
    id: &str,
    frame: Value,
) -> ReqResult<()> {
    let route_ok = jstr(&frame, "method") == Some(ce::COLONY_ROUTE_METHOD)
        && jstr(&frame, "path") == Some(ce::COLONY_ROUTE_PATH);
    let body_b64 = jstr(&frame, "body").ok_or_else(|| reply_err("Unsupported route"))?;
    let body = ct::decode_base64_std(body_b64)
        .map_err(|_| reply_err("Malformed request body encoding"))?;
    if !route_ok {
        return Err(reply_err("Unsupported route"));
    }
    if !ce::is_sealed_request_body(&body) {
        return Err(reply_err(
            "Unencrypted request refused: this worker only serves end-to-end encrypted requests",
        ));
    }
    let sealed =
        ce::inspect_sealed_request(&body, &keys.address).map_err(|e| reply_err(e.to_string()))?;
    if sealed.model != plan.service {
        return Err(reply_err(format!("Not serving {}", sealed.model)));
    }
    let now_unix = ce::unix_now_secs();
    let mut check_max_tokens = None;
    let mut channel = ChannelGuard {
        state,
        gen_id,
        owed: None,
        started: false,
    };
    let non_ch = state.with_proto(|p| {
        let price = p.prices.get(&sealed.model).copied();
        p.gate.admit_non_channel(&NonChannelCheck {
            buyer: sealed.buyer.as_deref(),
            channel: sealed.channel.as_deref(),
            pool_check: frame.get("check").and_then(Value::as_bool) == Some(true),
            body_bytes: sealed.body_bytes,
            price: price.as_ref(),
            free_per_hour: plan.free_per_hour,
            now_unix,
        })
    });
    let kind = match non_ch {
        Some(NonChannelAdmission::Check { max_tokens }) => {
            check_max_tokens = Some(max_tokens);
            "check"
        }
        Some(NonChannelAdmission::Free) => {
            let (Some(b), Some(exp)) = (sealed.binding_hex.as_deref(), sealed.expires) else {
                return Err(reply_err("Free requests must be signed by the buyer"));
            };
            state.with_proto(|p| -> ReqResult<()> {
                p.gate.claim_once(b, exp, now_unix).map_err(reply_err)?;
                p.gate.record_free_accepted(now_unix);
                Ok(())
            })?;
            "free"
        }
        Some(NonChannelAdmission::Refused(r)) => return Err(reply_err(r)),
        None => {
            channel.owed =
                Some(verify_paid_channel(state, plan, keys, gen_id, &sealed, now_unix).await?);
            "paid"
        }
    };

    let mut opened =
        ce::decrypt_sealed_request(sealed, keys).map_err(|e| reply_err(e.to_string()))?;
    let mut inner: Value = serde_json::from_slice(&opened.body)
        .map_err(|_| reply_err("Decrypted request is not valid JSON"))?;
    let stream = inner
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    inner["model"] = json!(plan.model_id);
    if stream {
        let mut merged = inner
            .get("stream_options")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        merged.insert("include_usage".into(), json!(true));
        inner["stream_options"] = Value::Object(merged);
    }
    if let Some(max_tok) = check_max_tokens {
        let cur = inner
            .get("max_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(u64::from(max_tok))
            .clamp(1, u64::from(max_tok));
        inner["max_tokens"] = json!(cur);
        inner["reasoning_effort"] = json!("none");
        inner["chat_template_kwargs"] = json!({ "enable_thinking": false });
    }
    let fwd = serde_json::to_vec(&inner)
        .map_err(|_| reply_err("Could not encode local model request"))?;
    state
        .with_proto_gen(gen_id, |p| {
            if p.snap.phase != "sharing" || p.user_paused {
                return Err(reply_err("Worker is paused or not sharing"));
            }
            let ctr = match kind {
                "check" => &mut p.snap.health_checks,
                "free" => &mut p.snap.free_requests,
                _ => &mut p.snap.metered_requests,
            };
            *ctr = ctr.saturating_add(1);
            Ok(())
        })
        .ok_or(None)??;
    let out = RespOut(sink, id);
    let _ = send_val(sink, json!({ "t": "accepted", "id": id }));
    let mut answered: Option<ColonyUsageCounts> = None;
    let inf_res = ct::complete_local_inference(&plan.local_base_url, fwd, stream, |ev, usage| {
        if !channel.started {
            out.start(200, "text/event-stream")?;
            channel.started = true;
        }
        let sc = opened
            .sealer
            .seal_event(&ev, 200, usage.as_ref())
            .map_err(|e| e.to_string())?;
        out.chunk(&sc)
    })
    .await;

    match inf_res {
        Ok(LocalInferenceResult::Streamed { status, counts }) => {
            if !channel.started {
                out.start(status, "text/event-stream").map_err(|_| None)?;
                channel.started = true;
            }
            if let Ok(tail) = opened.sealer.finish(status)
                && out.chunk(&tail).is_ok()
                && out.end().is_ok()
            {
                answered = Some(counts);
            }
        }
        Ok(LocalInferenceResult::Buffered {
            status,
            body,
            usage,
            counts,
        }) => {
            if let Ok(sb) = opened.sealer.seal_body(&body, status, usage.as_ref()) {
                if sb.len() > ce::COLONY_MAX_BUFFERED_ANSWER_BYTES {
                    let msg = br#"{"error":{"message":"Response exceeds pool buffered limit","type":"invalid_request_error"}}"#;
                    if let Ok(se) = opened.sealer.seal_body(msg, 413, None) {
                        let _ = out.buffered(413, &se, &mut false);
                    }
                } else if out.buffered(status, &sb, &mut channel.started) {
                    answered = Some(counts);
                }
            }
        }
        Err(err) if !channel.started => {
            out.error(&format!("Local model server error: {err}"));
        }
        Err(_) => {}
    }
    if let Some(counts) = answered {
        if let Some((ch, price)) = channel.owed.take() {
            state
                .with_proto_gen(gen_id, |p| {
                    p.ledger.sent(
                        id,
                        &ch,
                        price.cost_units(counts.prompt, counts.cached, counts.completion),
                    );
                })
                .ok_or(None)?;
        }
        persist_ledger_snapshot(state, 1, 0);
    }
    Ok(())
}

pub fn load_colony_plan_readonly(data_dir: &Path) -> Option<ColonyPlan> {
    let p = data_dir.join("antseed/colony-plan.json");
    let b = read_bounded_regular_file_if_present(&p, MAX_PLAN_FILE_BYTES, "colony-plan").ok()??;
    serde_json::from_slice(&b).ok()
}

pub fn save_colony_plan_atomic(data_dir: &Path, plan: &ColonyPlan) -> Result<(), String> {
    let dir = data_dir.join("antseed");
    let path = dir.join("colony-plan.json");
    if std::fs::symlink_metadata(&dir).is_ok() {
        reject_symlink_path(&dir).map_err(|e| format!("Refused symlink antseed dir: {e}"))?;
    }
    reject_symlink_path(&path).map_err(|e| format!("Refused symlink colony-plan.json: {e}"))?;
    make_owner_only_dir(&dir).map_err(|e| format!("Could not prepare antseed dir: {e}"))?;
    let bytes = serde_json::to_vec_pretty(plan)
        .map_err(|e| format!("Could not serialize colony plan: {e}"))?;
    write_owner_only_atomically(&path, &bytes)
        .map_err(|e| format!("Could not save colony plan: {e}"))
}

fn macos_probe_stdout(program: &str, args: &[&str]) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        use std::process::{Command, Stdio};
        let out = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (program, args);
        None
    }
}

pub fn detect_external_colony_running() -> bool {
    macos_probe_stdout("pgrep", &["-x", "AntseedColony"]).is_some()
}

pub fn detect_host_on_battery() -> bool {
    macos_probe_stdout("pmset", &["-g", "batt"]).is_some_and(|s| s.contains("Battery Power"))
}

pub fn detect_host_high_thermal() -> bool {
    macos_probe_stdout("pmset", &["-g", "therm"]).is_some_and(|txt| {
        txt.lines().any(|l| {
            l.contains("CPU_Speed_Limit")
                && l.split('=')
                    .nth(1)
                    .and_then(|v| v.trim().parse::<u32>().ok())
                    .is_some_and(|p| p < 60)
        })
    })
}
