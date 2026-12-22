//! Real 3-OS Local Benchmarks service wrapper (`cloak_core::benchmarks` + `BenchStore`).
//!
//! Guarantees strict loopback execution, Ed25519 JCS receipt verification, bounded progress
//! streaming with RAII abort-on-drop, and `PrivateCloud && !offline` opt-in submission gating.

pub use cloak_core::benchmarks::{
    BenchEnvelope, BenchError, BenchProgress, BenchRunConfig, BenchStore, BenchSubmissionReceipt,
    BenchSuiteKind, BenchVerification, DEFAULT_BENCH_API_URL, StoredBenchReceipt,
    is_strict_loopback_bench_url, signing_key_path, submission_endpoint_url, verify_envelope,
};

use cloak_core::benchmarks::{
    check_submission_allowed, run_benchmark_with_progress, submit_envelope_with_agent,
};
use cloak_core::storage::{reject_symlink_path, write_owner_only_atomically};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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

/// Owning RAII handle to a running loopback benchmark task; dropping cancels and aborts it.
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

/// Owning RAII handle to an opt-in HTTPS receipt submission task; aborts on policy downgrade/drop.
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

fn find_receipt_in(data_dir: &Path, sha: &str) -> Result<StoredBenchReceipt, BenchError> {
    BenchStore::new(data_dir)
        .list()?
        .into_iter()
        .find(|r| r.envelope.payload_sha256 == sha)
        .ok_or_else(|| {
            BenchError::Storage(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("benchmark receipt '{sha}' not found"),
            ))
        })
}

impl DesktopService {
    /// Strictly read-only listing of verified `BenchStore` receipts under `data_dir`.
    pub fn benchmark_list_receipts(&self) -> Result<Vec<StoredBenchReceipt>, BenchError> {
        BenchStore::new(&self.data_dir()).list()
    }

    /// Verifies and exports one receipt by `payload_sha256` as pretty-printed JSON.
    pub fn benchmark_export_receipt_json(
        &self,
        payload_sha256: &str,
    ) -> Result<String, BenchError> {
        let receipt = find_receipt_in(&self.data_dir(), payload_sha256)?;
        verify_envelope(&receipt.envelope)?;
        Ok(serde_json::to_string_pretty(&receipt.envelope)?)
    }

    /// Verifies and writes one receipt atomically (`0600`) to `dest_path`, refusing symlinks.
    pub fn benchmark_export_receipt_to_file(
        &self,
        payload_sha256: &str,
        dest_path: &Path,
    ) -> Result<PathBuf, BenchError> {
        reject_symlink_path(dest_path)?;
        let json = self.benchmark_export_receipt_json(payload_sha256)?;
        write_owner_only_atomically(dest_path, json.as_bytes())?;
        Ok(dest_path.to_path_buf())
    }

    /// Deletes one stored receipt and its submission metadata from `BenchStore`.
    pub fn benchmark_delete_receipt(&self, payload_sha256: &str) -> Result<(), BenchError> {
        BenchStore::new(&self.data_dir()).delete(payload_sha256)
    }

    /// Verifies an existing receipt and prepares an explicit opt-in preview before submission.
    pub fn benchmark_preview_submission(
        &self,
        payload_sha256: &str,
        api_base_url: Option<&str>,
    ) -> Result<BenchmarkSubmitPreview, BenchError> {
        let receipt = find_receipt_in(&self.data_dir(), payload_sha256)?;
        let verified = verify_envelope(&receipt.envelope)?;
        let destination_url =
            submission_endpoint_url(api_base_url.unwrap_or(DEFAULT_BENCH_API_URL))?;
        let parsed: serde_json::Value =
            serde_json::from_str(&receipt.envelope.payload_canonical_json)?;
        Ok(BenchmarkSubmitPreview {
            payload_sha256: verified.payload_sha256,
            model_name: verified.payload.model.display_name,
            suite_id: verified.payload.suite.id,
            headline: verified.payload.metrics.headline_value,
            evidence_tier: verified.evidence_tier,
            signer_key_id: verified.signer_key_id,
            destination_url,
            canonical_json_pretty: serde_json::to_string_pretty(&parsed)?,
            bytes_to_send: serde_json::to_vec(&receipt.envelope)?.len(),
        })
    }

    /// Validates strict loopback endpoint and spawns a real loopback benchmark on `RuntimeBridge`.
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
        let endpoint = req.endpoint.trim().to_owned();
        if !is_strict_loopback_bench_url(&endpoint) {
            return Err(BenchError::NonLoopbackEndpoint(req.endpoint));
        }
        let data_dir = self.data_dir();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = smol::channel::bounded::<BenchmarkRunEvent>(64);
        let cancel_task = Arc::clone(&cancel);
        let progress_tx = tx.clone();
        let engine = req.runtime_engine.trim();
        let cfg = BenchRunConfig {
            suite: req.suite,
            endpoint: endpoint.clone(),
            model_id: req.model_id.trim().to_owned(),
            display_name: req.display_name,
            runtime_engine: if engine.is_empty() {
                "Local server"
            } else {
                engine
            }
            .into(),
            api_key: req.api_key,
            cloak_channel: DESKTOP_CHANNEL.into(),
            key_path: Some(signing_key_path(&data_dir)),
            save_bench_dir: None,
            ..BenchRunConfig::default()
        };
        let join = self.runtime_bridge().spawn(async move {
            let on_progress = |p| {
                let _ = progress_tx.try_send(BenchmarkRunEvent::Progress(p));
            };
            let outcome =
                match run_benchmark_with_progress(&cfg, Some(&cancel_task), Some(&on_progress))
                    .await
                {
                    Ok(_) if cancel_task.load(Ordering::Acquire) => BenchmarkRunEvent::Cancelled,
                    Ok(env) => BenchStore::new(&data_dir).save(&env).map_or_else(
                        |e| BenchmarkRunEvent::Failed(e.to_string()),
                        |s| BenchmarkRunEvent::Completed(Box::new(s)),
                    ),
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

    /// Policy-gated opt-in submission (`PrivateCloud && !offline`) with `verify_envelope` check.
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
        if offline {
            return Err(BenchError::BlockedByLocalOnlyProfile);
        }
        check_submission_allowed(profile)?;
        let data_dir = self.data_dir();
        let envelope = find_receipt_in(&data_dir, payload_sha256)?.envelope;
        verify_envelope(&envelope)?;
        let api_base = api_base_url.unwrap_or(DEFAULT_BENCH_API_URL).to_owned();
        let _ = submission_endpoint_url(&api_base)?;

        let (tx, rx) = smol::channel::bounded(4);
        let sha_owned = payload_sha256.to_owned();
        let user_agent = format!(
            "Regents-Cloak-Desktop/{} ({DESKTOP_CHANNEL})",
            env!("CARGO_PKG_VERSION")
        );
        let join = self.runtime_bridge().spawn(async move {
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
}
