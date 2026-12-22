//! Real 3-OS Local Benchmarks service wrapper (`cloak_core::benchmarks` + `BenchStore`).
//!
//! Guarantees:
//! - Deterministic suites (`speed-mem-v1`, `tool-call-v1`) execute strictly against loopback
//!   (`127.0.0.1`, `localhost`, `[::1]`) with zero external egress.
//! - Live `BenchProgress` updates stream over a bounded `smol::channel` with RAII cancellation
//!   and abort-on-drop handles.
//! - Receipts are signed with Ed25519 over domain-separated canonical JCS payloads and verified
//!   via `cloak_core::benchmarks::verify_envelope`.
//! - Opt-in submission (`submit_envelope_with_agent`) is strictly gated on
//!   `SecurityProfile::PrivateCloud && !offline_session_enforced` with explicit preview before
//!   dispatch and immediate abort on privacy downgrade.

pub use cloak_core::benchmarks::{
    BenchEnvelope, BenchError, BenchProgress, BenchRunConfig, BenchStore, BenchSubmissionReceipt,
    BenchSuiteKind, BenchVerification, DEFAULT_BENCH_API_URL, StoredBenchReceipt,
    is_strict_loopback_bench_url, signing_key_path, submission_endpoint_url, verify_envelope,
};

use cloak_core::benchmarks::{
    check_submission_allowed, run_benchmark_with_progress, submit_envelope_with_agent,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{reject_symlink_path, write_owner_only_atomically};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::runtime_bridge::RuntimeBridge;
use crate::service::{DesktopService, wire_to_profile};

#[derive(Debug, Clone)]
pub struct BenchmarkRunRequest {
    pub suite: BenchSuiteKind,
    pub endpoint: String,
    pub model_id: String,
    pub display_name: Option<String>,
    pub runtime_engine: String,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone)]
pub enum BenchmarkRunEvent {
    Progress(BenchProgress),
    Completed(Box<StoredBenchReceipt>),
    Cancelled,
    Failed(String),
}

/// Owning RAII handle to a running loopback benchmark task on `RuntimeBridge`.
/// Dropping aborts the Tokio task and sets cooperative cancellation immediately.
pub struct ActiveBenchmarkHandle {
    pub generation: u64,
    pub suite: BenchSuiteKind,
    pub endpoint: String,
    cancel: Arc<AtomicBool>,
    abort: Option<tokio::task::AbortHandle>,
}

impl ActiveBenchmarkHandle {
    pub fn request_cancel(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Some(handle) = self.abort.take() {
            handle.abort();
        }
    }

    pub fn mark_finished(&mut self) {
        self.abort = None;
    }
}

impl Drop for ActiveBenchmarkHandle {
    fn drop(&mut self) {
        self.request_cancel();
    }
}

/// Owning RAII handle to an opt-in HTTPS receipt submission task (`submit_envelope_with_agent`).
/// Immediately aborts the outbound request on policy downgrade (`LocalOnly`/`OfflineSession`) or drop.
pub struct ActiveBenchmarkSubmitHandle {
    pub generation: u64,
    pub payload_sha256: String,
    abort: Option<tokio::task::AbortHandle>,
}

impl ActiveBenchmarkSubmitHandle {
    pub fn cancel_and_abort(&mut self) {
        if let Some(handle) = self.abort.take() {
            handle.abort();
        }
    }

    pub fn mark_finished(&mut self) {
        self.abort = None;
    }
}

impl Drop for ActiveBenchmarkSubmitHandle {
    fn drop(&mut self) {
        self.cancel_and_abort();
    }
}

/// Explicit opt-in submission preview verified before user confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchmarkSubmitPreview {
    pub payload_sha256: String,
    pub model_name: String,
    pub suite_id: String,
    pub headline: String,
    pub evidence_tier: String,
    pub signer_key_id: Option<String>,
    pub destination_url: String,
    pub canonical_json_pretty: String,
    pub bytes_to_send: usize,
}

const DESKTOP_CHANNEL: &str = if cfg!(target_os = "macos") {
    "desktop-macos"
} else if cfg!(target_os = "windows") {
    "desktop-windows"
} else if cfg!(target_os = "linux") {
    "desktop-linux"
} else {
    "desktop-unix"
};

fn desktop_bench_user_agent() -> String {
    format!(
        "Regents-Cloak-Desktop/{} ({DESKTOP_CHANNEL})",
        env!("CARGO_PKG_VERSION"),
    )
}

/// Strictly read-only listing of verified `BenchStore` receipts under `data_dir`.
pub fn list_receipts_in(data_dir: &Path) -> Result<Vec<StoredBenchReceipt>, BenchError> {
    BenchStore::new(data_dir).list()
}

/// Verifies and exports one receipt by `payload_sha256` as pretty-printed JSON.
pub fn export_receipt_json_in(data_dir: &Path, payload_sha256: &str) -> Result<String, BenchError> {
    let receipt = find_receipt_in(data_dir, payload_sha256)?;
    verify_envelope(&receipt.envelope)?;
    Ok(serde_json::to_string_pretty(&receipt.envelope)?)
}

/// Verifies and writes one receipt atomically (`0600`) to `dest_path`, refusing symlinks.
pub fn export_receipt_to_file_in(
    data_dir: &Path,
    payload_sha256: &str,
    dest_path: &Path,
) -> Result<PathBuf, BenchError> {
    reject_symlink_path(dest_path)?;
    let json = export_receipt_json_in(data_dir, payload_sha256)?;
    write_owner_only_atomically(dest_path, json.as_bytes())?;
    Ok(dest_path.to_path_buf())
}

/// Deletes one stored receipt and its submission metadata from `BenchStore`.
pub fn delete_receipt_in(data_dir: &Path, payload_sha256: &str) -> Result<(), BenchError> {
    BenchStore::new(data_dir).delete(payload_sha256)
}

/// Verifies an existing receipt and prepares an explicit opt-in preview before submission.
pub fn preview_submission_in(
    data_dir: &Path,
    payload_sha256: &str,
    api_base_url: Option<&str>,
) -> Result<BenchmarkSubmitPreview, BenchError> {
    let receipt = find_receipt_in(data_dir, payload_sha256)?;
    let verified = verify_envelope(&receipt.envelope)?;
    let destination_url = submission_endpoint_url(api_base_url.unwrap_or(DEFAULT_BENCH_API_URL))?;
    let parsed_val: serde_json::Value =
        serde_json::from_str(&receipt.envelope.payload_canonical_json)?;
    let canonical_json_pretty = serde_json::to_string_pretty(&parsed_val)?;
    let wire_bytes = serde_json::to_vec(&receipt.envelope)?.len();
    Ok(BenchmarkSubmitPreview {
        payload_sha256: verified.payload_sha256,
        model_name: verified.payload.model.display_name,
        suite_id: verified.payload.suite.id,
        headline: verified.payload.metrics.headline_value,
        evidence_tier: verified.evidence_tier,
        signer_key_id: verified.signer_key_id,
        destination_url,
        canonical_json_pretty,
        bytes_to_send: wire_bytes,
    })
}

/// Validates strict loopback endpoint and spawns a real loopback benchmark on `bridge`.
pub fn start_benchmark_run_in(
    bridge: &RuntimeBridge,
    data_dir: PathBuf,
    generation: u64,
    req: BenchmarkRunRequest,
) -> Result<
    (
        ActiveBenchmarkHandle,
        smol::channel::Receiver<BenchmarkRunEvent>,
    ),
    BenchError,
> {
    let endpoint = req.endpoint.trim().to_owned();
    if !is_strict_loopback_bench_url(&endpoint) {
        return Err(BenchError::NonLoopbackEndpoint(req.endpoint));
    }

    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = smol::channel::bounded::<BenchmarkRunEvent>(64);
    let cancel_task = Arc::clone(&cancel);
    let progress_tx = tx.clone();

    let cfg = BenchRunConfig {
        suite: req.suite,
        endpoint: endpoint.clone(),
        model_id: req.model_id.trim().to_owned(),
        display_name: req.display_name.clone(),
        runtime_engine: if req.runtime_engine.trim().is_empty() {
            "Local server".into()
        } else {
            req.runtime_engine.trim().to_owned()
        },
        api_key: req.api_key.clone(),
        cloak_channel: DESKTOP_CHANNEL.into(),
        key_path: Some(signing_key_path(&data_dir)),
        save_bench_dir: None,
        ..BenchRunConfig::default()
    };

    let join = bridge.spawn(async move {
        let on_progress = move |prog: BenchProgress| {
            let _ = progress_tx.try_send(BenchmarkRunEvent::Progress(prog));
        };
        let outcome =
            match run_benchmark_with_progress(&cfg, Some(&cancel_task), Some(&on_progress)).await {
                Ok(_envelope) if cancel_task.load(Ordering::Acquire) => {
                    BenchmarkRunEvent::Cancelled
                }
                Ok(envelope) => match BenchStore::new(&data_dir).save(&envelope) {
                    Ok(stored) => BenchmarkRunEvent::Completed(Box::new(stored)),
                    Err(e) => BenchmarkRunEvent::Failed(e.to_string()),
                },
                Err(BenchError::Cancelled) => BenchmarkRunEvent::Cancelled,
                Err(e) => BenchmarkRunEvent::Failed(e.to_string()),
            };
        let _ = tx.send(outcome).await;
    });

    Ok((
        ActiveBenchmarkHandle {
            generation,
            suite: req.suite,
            endpoint,
            cancel,
            abort: Some(join.abort_handle()),
        },
        rx,
    ))
}

/// Policy-gated opt-in submission (`PrivateCloud && !offline`) with `verify_envelope` check before
/// spawning any outbound socket.
pub fn submit_receipt_in(
    bridge: &RuntimeBridge,
    data_dir: PathBuf,
    profile: SecurityProfile,
    offline_session_enforced: bool,
    generation: u64,
    payload_sha256: &str,
    api_base_url: Option<&str>,
) -> Result<
    (
        ActiveBenchmarkSubmitHandle,
        smol::channel::Receiver<Result<BenchSubmissionReceipt, String>>,
    ),
    BenchError,
> {
    if offline_session_enforced {
        return Err(BenchError::BlockedByLocalOnlyProfile);
    }
    check_submission_allowed(profile)?;
    let receipt = find_receipt_in(&data_dir, payload_sha256)?;
    verify_envelope(&receipt.envelope)?;
    let api_base = api_base_url.unwrap_or(DEFAULT_BENCH_API_URL).to_owned();
    let _ = submission_endpoint_url(&api_base)?;

    let (tx, rx) = smol::channel::bounded(4);
    let envelope = receipt.envelope;
    let sha_owned = payload_sha256.to_owned();
    let user_agent = desktop_bench_user_agent();

    let join = bridge.spawn(async move {
        let res = submit_envelope_with_agent(&envelope, profile, &api_base, &user_agent)
            .await
            .and_then(|sub| {
                BenchStore::new(&data_dir).record_submission(&sha_owned, sub.clone())?;
                Ok(sub)
            })
            .map_err(|e| e.to_string());
        let _ = tx.send(res).await;
    });

    Ok((
        ActiveBenchmarkSubmitHandle {
            generation,
            payload_sha256: payload_sha256.to_owned(),
            abort: Some(join.abort_handle()),
        },
        rx,
    ))
}

fn find_receipt_in(
    data_dir: &Path,
    payload_sha256: &str,
) -> Result<StoredBenchReceipt, BenchError> {
    BenchStore::new(data_dir)
        .list()?
        .into_iter()
        .find(|r| r.envelope.payload_sha256 == payload_sha256)
        .ok_or_else(|| {
            BenchError::Storage(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("benchmark receipt '{payload_sha256}' not found"),
            ))
        })
}

impl DesktopService {
    pub fn benchmark_list_receipts(&self) -> Result<Vec<StoredBenchReceipt>, BenchError> {
        list_receipts_in(&self.data_dir())
    }

    pub fn benchmark_export_receipt_json(
        &self,
        payload_sha256: &str,
    ) -> Result<String, BenchError> {
        export_receipt_json_in(&self.data_dir(), payload_sha256)
    }

    pub fn benchmark_export_receipt_to_file(
        &self,
        payload_sha256: &str,
        dest_path: &Path,
    ) -> Result<PathBuf, BenchError> {
        export_receipt_to_file_in(&self.data_dir(), payload_sha256, dest_path)
    }

    pub fn benchmark_delete_receipt(&self, payload_sha256: &str) -> Result<(), BenchError> {
        delete_receipt_in(&self.data_dir(), payload_sha256)
    }

    pub fn benchmark_preview_submission(
        &self,
        payload_sha256: &str,
        api_base_url: Option<&str>,
    ) -> Result<BenchmarkSubmitPreview, BenchError> {
        preview_submission_in(&self.data_dir(), payload_sha256, api_base_url)
    }

    pub fn benchmark_start_run(
        &self,
        generation: u64,
        req: BenchmarkRunRequest,
    ) -> Result<
        (
            ActiveBenchmarkHandle,
            smol::channel::Receiver<BenchmarkRunEvent>,
        ),
        BenchError,
    > {
        start_benchmark_run_in(self.runtime_bridge(), self.data_dir(), generation, req)
    }

    pub fn benchmark_submit_receipt(
        &self,
        generation: u64,
        payload_sha256: &str,
        api_base_url: Option<&str>,
    ) -> Result<
        (
            ActiveBenchmarkSubmitHandle,
            smol::channel::Receiver<Result<BenchSubmissionReceipt, String>>,
        ),
        BenchError,
    > {
        let (profile, offline) = {
            let g = self.inner.lock().expect("service lock");
            (
                wire_to_profile(&g.meta.security_profile),
                g.meta.offline_session_enforced,
            )
        };
        submit_receipt_in(
            self.runtime_bridge(),
            self.data_dir(),
            profile,
            offline,
            generation,
            payload_sha256,
            api_base_url,
        )
    }
}
