//! Pure GPUI re-export shim for SHA-256 verified local model downloads.
//! All disk inspection, policy gating, and `RuntimeBridge` download execution live in
//! `cloak_desktop_service::domains::local_runtime::model_download`.

#[cfg(test)]
use cloak_core::models::{CatalogModelSpec, ModelError};
#[cfg(test)]
use cloak_core::security_profile::SecurityProfile;
#[cfg(test)]
use cloak_desktop_service::RuntimeBridge;
pub(crate) use cloak_desktop_service::domains::local_runtime::model_download::{
    ActiveDownloadView, ActiveModelDownload, ModelDownloadEvent, ModelDownloadOutcome,
    ModelDownloadRequest, ModelDownloadStartError, adapter_catalog_spec,
    delete_curated_model_on_disk, pinned_unfiltered_lora_rows, resolve_downloadable_model_spec,
    scan_local_models_dir_readonly, spawn_model_download, validate_model_download_request,
};
#[cfg(test)]
pub(crate) use cloak_desktop_service::domains::local_runtime::model_download::{
    ModelDownloadFailureKind, classify_download_outcome,
};
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use std::time::{Duration, Instant};

use crate::spheres::local::registry::direct_downloads_allowed;
use crate::spheres::local::state::{LocalUiState, LocalWorkspaceGlobal};
use crate::workspace::WorkspaceWindow;
use cloak_core::models::{
    DEFAULT_HUGGINGFACE_BASE_URL, ModelDownloadPhase, ModelDownloadProgress, RewordingModelSpec,
};
use cloak_ui_kit::{Format, NoticeTone};
use gpui_kit::{App, Context};

fn percent_u64(done: u64, total: u64) -> u64 {
    if total > 0 {
        (((done as u128) * 100) / (total as u128)).min(100) as u64
    } else {
        0
    }
}

pub(super) fn download_progress(done: u64, total: u64) -> (u64, String) {
    (
        percent_u64(done, total),
        format!("{} / {}", Format::bytes(done), Format::bytes(total)),
    )
}

fn describe_model_progress(
    prog: &ModelDownloadProgress,
    waiting: bool,
) -> (Option<u64>, &'static str, Option<String>, String) {
    let file = format!(
        "file {}/{}",
        prog.file_index.saturating_add(1),
        prog.total_files.max(1)
    );
    let (ov_done, ov_tot) = (prog.overall_bytes_downloaded, prog.overall_total_bytes);
    let (f_done, f_tot) = (prog.file_bytes_downloaded, prog.file_total_bytes);
    let fmt = |done, total: u64| -> (Option<u64>, Option<String>) {
        if done == 0 || total == 0 {
            return (None, None);
        }
        let (p, b) = download_progress(done, total.max(done));
        (Some(p), Some(format!("{b} ({p}%)")))
    };
    let (pct, label, detail) = match prog.phase {
        ModelDownloadPhase::WaitingForLock => (None, "Waiting for another download", None),
        ModelDownloadPhase::ReusingCache => {
            let (p, d) = if f_tot > 0 && f_done >= f_tot {
                fmt(ov_done, ov_tot)
            } else {
                (None, None)
            };
            let lbl = Format::pick(p.is_some(), "Reused local cache", "Reusing local cache");
            (p, lbl, d)
        }
        ModelDownloadPhase::HashingPartial => (None, "Checking saved partial", None),
        ModelDownloadPhase::Verifying => (None, "Verifying SHA-256", None),
        ModelDownloadPhase::Downloading if ov_done == 0 && f_done == 0 => (
            (ov_tot > 0).then_some(0),
            "Connecting",
            (ov_tot > 0).then(|| download_progress(0, ov_tot).1),
        ),
        ModelDownloadPhase::Downloading if ov_tot > 0 && ov_done >= ov_tot => {
            (None, "Verifying SHA-256", None)
        }
        ModelDownloadPhase::Downloading => {
            let (p, d) = fmt(ov_done, ov_tot);
            (p, "Downloading", d.or_else(|| Some(Format::bytes(ov_done))))
        }
    };
    (
        pct,
        if waiting { "Waiting for server" } else { label },
        detail,
        file,
    )
}

pub(super) fn active_download_short_status(dl: &ActiveDownloadView) -> String {
    if dl.cancelling {
        return "Cancelling…".into();
    }
    match &dl.last_progress {
        None => "Connecting…".into(),
        Some(p) => match describe_model_progress(p, dl.waiting_for_server) {
            (Some(pct), lbl, _, _) => format!("{lbl} ({pct}%)"),
            (None, lbl, _, _) => format!("{lbl}…"),
        },
    }
}

pub(super) fn format_download_progress_notice(
    name: &str,
    prog: &ModelDownloadProgress,
    waiting: bool,
) -> String {
    let (_, label, detail, file) = describe_model_progress(prog, waiting);
    match detail {
        Some(d) => format!("{label} ({name}): {d} · {file}"),
        None => format!("{label} ({name}) · {file}…"),
    }
}

pub(super) fn active_download_phase_label(dl: &ActiveDownloadView) -> &'static str {
    if dl.cancelling {
        return "Cancelling";
    }
    match &dl.last_progress {
        None => "Connecting",
        Some(prog) => describe_model_progress(prog, dl.waiting_for_server).1,
    }
}

pub(super) fn active_download_line(dl: &ActiveDownloadView) -> (Option<u64>, String) {
    if let Some(prog) = &dl.last_progress {
        let (pct, label, detail, file) = describe_model_progress(prog, dl.waiting_for_server);
        let path = Format::middle_truncate(&prog.file_path, 36);
        if dl.cancelling {
            let (c_pct, c_det) =
                if prog.overall_bytes_downloaded > 0 && prog.overall_total_bytes > 0 {
                    let (p, b) =
                        download_progress(prog.overall_bytes_downloaded, prog.overall_total_bytes);
                    (Some(p), format!(" {b} ({p}%)"))
                } else {
                    (None, String::new())
                };
            (c_pct, format!("Cancelling{c_det} · {file}: {path}"))
        } else {
            let line = match detail {
                Some(d) => format!("{label} {d} · {file}: {path}"),
                None => format!("{label} · {file}: {path}…"),
            };
            (pct, line)
        }
    } else if dl.cancelling {
        (None, "Cancelling active download…".to_owned())
    } else if dl.total_bytes > 0 {
        (
            None,
            format!(
                "Connecting to download ({} across {})…",
                Format::bytes(dl.total_bytes),
                Format::plural(dl.total_files, "file", "files")
            ),
        )
    } else {
        (None, "Connecting to download…".to_owned())
    }
}

fn notice_matches_rewriter(state: &LocalUiState, pin: &RewordingModelSpec) -> Option<String> {
    state.status_notice.clone().filter(|s| {
        s.contains(&pin.label)
            || s.contains(&pin.name)
            || state.blocked_download_label.as_deref() == Some(pin.label.as_str())
    })
}

fn existing_window_local_ui<'a>(window_id: &str, cx: &'a App) -> Option<&'a LocalUiState> {
    cx.try_global::<LocalWorkspaceGlobal>()?
        .windows
        .get(window_id)
        .map(|ent| ent.read(cx))
}

#[derive(Default)]
pub(crate) struct RewriterDownloadView {
    pub button: Option<&'static str>,
    pub disabled: bool,
    pub installed: bool,
    pub dismiss: bool,
    pub bar: Option<(u64, NoticeTone)>,
    pub message: Option<String>,
}

impl WorkspaceWindow {
    pub(crate) fn should_show_rewriter_download(
        &self,
        pin: &RewordingModelSpec,
        door_installed: bool,
        cx: &App,
    ) -> bool {
        if !door_installed {
            return true;
        }
        existing_window_local_ui(&self.window_id, cx).is_some_and(|st| {
            st.active_download
                .as_ref()
                .is_some_and(|d| d.matches_model(&pin.name, None))
                || notice_matches_rewriter(st, pin).is_some()
        })
    }

    pub(crate) fn rewriter_download_source_urls(pin: &RewordingModelSpec) -> (String, Vec<String>) {
        let mut urls = Vec::with_capacity(pin.files.len());
        if let Some(w) = pin.files.iter().find(|f| f.is_weights_gguf()) {
            urls.push(w.download_url(DEFAULT_HUGGINGFACE_BASE_URL));
        }
        for file in &pin.files {
            let u = file.download_url(DEFAULT_HUGGINGFACE_BASE_URL);
            if !urls.contains(&u) {
                urls.push(u);
            }
        }
        let primary = urls.first().cloned().unwrap_or_default();
        (primary, urls)
    }

    pub(crate) fn rewriter_download_ui(
        &self,
        pin: &RewordingModelSpec,
        door_installed: bool,
        cx: &App,
    ) -> RewriterDownloadView {
        use cloak_core::security_profile::SecurityProfile as SP;
        let state = existing_window_local_ui(&self.window_id, cx);
        let active = state
            .and_then(|s| s.active_download.as_ref())
            .filter(|d| d.matches_model(&pin.name, None));
        let other_active = state
            .and_then(|s| s.active_download.as_ref())
            .filter(|d| !d.matches_model(&pin.name, None));
        let observed = state.and_then(|s| s.observed_model_statuses.get(&pin.name));
        let notice = state.and_then(|s| notice_matches_rewriter(s, pin));
        let sess = self.session.read(cx);
        let locked = sess.locked;
        let in_break = self.is_any_break_ui_active(cx);
        let readonly = self.service.has_external_readonly_host();

        if let Some(dl) = active {
            let (pct, line) = active_download_line(&dl.view());
            let bar = pct.map(|p| (p, NoticeTone::InfoBlue));
            return RewriterDownloadView {
                button: (!dl.cancelling).then_some("Cancel"),
                disabled: locked || in_break || readonly,
                message: Some(line),
                bar,
                ..Default::default()
            };
        }

        if door_installed || observed.is_some_and(|st| st.installed) {
            return RewriterDownloadView {
                installed: true,
                dismiss: door_installed && notice.is_some(),
                message: notice,
                ..Default::default()
            };
        }

        let saved = observed.map_or(0, |st| st.installed_bytes.saturating_add(st.partial_bytes));
        let has_partials = observed.is_some_and(|st| st.can_resume());
        let btn_label = Format::pick(has_partials, "Resume", "Download");
        let bar = (saved > 0 && pin.total_bytes > 0)
            .then(|| (percent_u64(saved, pin.total_bytes), NoticeTone::Neutral));
        let blocked =
            !direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        let dis = other_active.is_some() || blocked || locked || in_break || readonly;
        let message = if let Some(other) = other_active {
            Some(format!("Downloading {} first.", other.display_name))
        } else if locked {
            Some("Unlock Cloak to download.".into())
        } else if readonly {
            Some("Downloads are unavailable in read-only mode.".into())
        } else if blocked {
            let why = if sess.offline_session_enforced {
                "Offline Session"
            } else if sess.security_profile == SP::AnonCloud {
                "Anon only"
            } else {
                "Local only"
            };
            Some(format!(
                "{why} blocks direct downloads. You can import a local copy."
            ))
        } else {
            notice.or_else(|| (saved > 0).then(|| format!("{} saved", Format::bytes(saved))))
        };
        RewriterDownloadView {
            button: Some(btn_label),
            disabled: dis,
            bar,
            message,
            ..Default::default()
        }
    }

    pub(crate) fn dismiss_rewriter_download_notice(
        &self,
        pin: &RewordingModelSpec,
        cx: &mut Context<Self>,
    ) {
        let Some(ent) = cx
            .try_global::<LocalWorkspaceGlobal>()
            .and_then(|g| g.windows.get(&self.window_id))
            .cloned()
        else {
            return;
        };
        ent.update(cx, |s, cx| {
            if notice_matches_rewriter(s, pin).is_some() {
                s.status_notice = None;
            }
            if s.blocked_download_label.as_deref() == Some(pin.label.as_str()) {
                s.blocked_download_label = None;
            }
            cx.notify();
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::models::{ModelFileSpec, ModelRole, inspect_model_on_disk};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    const TEST_CHUNK: &[u8] = b"cloak-desktop-live-model-download-test-payload-";
    const TEST_REPEATS: usize = 512;
    const TEST_PAYLOAD_SHA256: &str =
        "91628db8b8b53697cb7618e0cc2f3402dd1cd93b7146fa8a4478f4f573194a6c";

    fn test_payload() -> Vec<u8> {
        TEST_CHUNK.repeat(TEST_REPEATS)
    }

    fn make_test_spec(id: &str, size: u64, sha256: &str) -> CatalogModelSpec {
        CatalogModelSpec {
            id: id.into(),
            manifest_name: id.into(),
            display_name: "Test Verified GGUF".into(),
            role: ModelRole::FastSmall,
            role_title: "Fast & small".into(),
            catalog_category: Default::default(),
            summary: "Loopback verification model".into(),
            repo: "regents/test-model".into(),
            revision: "deadbeef0123456789abcdef0123456789abcdef".into(),
            license: "mit".into(),
            declared_license: Some("mit".into()),
            engine: "llama.cpp".into(),
            is_gguf: true,
            has_mmproj: false,
            total_bytes: size,
            memory_gib: 1.0,
            context_tokens: 4096,
            files: vec![ModelFileSpec {
                path: "weights.gguf".into(),
                remote_path: "weights.gguf".into(),
                source_repo: "regents/test-model".into(),
                source_revision: "deadbeef0123456789abcdef0123456789abcdef".into(),
                size,
                sha256: sha256.into(),
            }],
            unfiltered_lora: None,
            min_engine_build: None,
            drafters: Vec::new(),
        }
    }

    fn read_http_request_headers(stream: &mut std::net::TcpStream) -> String {
        let mut buf = Vec::with_capacity(1024);
        let mut chunk = [0u8; 1024];
        while buf.len() < 16_384 {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    fn spawn_loopback_http_server(
        payload: Vec<u8>,
        chunk_delay: Option<Duration>,
        hang_without_headers: bool,
    ) -> (String, Arc<AtomicUsize>, Arc<AtomicBool>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        listener
            .set_nonblocking(true)
            .expect("set_nonblocking listener");
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let hits_bg = Arc::clone(&hits);
        let stop_bg = Arc::clone(&stop);

        std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        hits_bg.fetch_add(1, Ordering::SeqCst);
                        let body = payload.clone();
                        let stop_conn = Arc::clone(&stop_bg);
                        std::thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                            let _ = read_http_request_headers(&mut stream);
                            if hang_without_headers {
                                while !stop_conn.load(Ordering::Relaxed) {
                                    std::thread::sleep(Duration::from_millis(20));
                                }
                                return;
                            }
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            if stream.write_all(hdr.as_bytes()).is_err() {
                                return;
                            }
                            if let Some(delay) = chunk_delay {
                                for chunk in body.chunks(256) {
                                    if stop_conn.load(Ordering::Relaxed)
                                        || stream.write_all(chunk).is_err()
                                    {
                                        return;
                                    }
                                    let _ = stream.flush();
                                    std::thread::sleep(delay);
                                }
                            } else {
                                let _ = stream.write_all(&body);
                                let _ = stream.flush();
                            }
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        (format!("http://{addr}"), hits, stop)
    }

    #[test]
    fn resolves_only_curated_pinned_models_and_rejects_unpinned_or_unsafe_ids() {
        assert_eq!(
            resolve_downloadable_model_spec("qwen4-35b-a3b-ud-q3")
                .expect("qwen4 pinned")
                .id,
            "qwen4-35b-a3b-ud-q3"
        );
        assert_eq!(
            resolve_downloadable_model_spec("inkling-mini-ora-2.6bpw")
                .expect("manifest alias pinned")
                .id,
            "inkling-2-mini-2.6"
        );
        assert_eq!(
            resolve_downloadable_model_spec("qwen35-4b-vmlx")
                .expect("qwen35 vMLX variant pinned")
                .id,
            "qwen35-4b-vmlx"
        );
        assert_eq!(
            resolve_downloadable_model_spec("nvidia-nemotron-3.5-decision-8b-nvfp4")
                .expect("Nemotron pinned in 0.11.5 curated catalog")
                .id,
            "nvidia-nemotron-3.5-decision-8b-nvfp4"
        );
        assert!(resolve_downloadable_model_spec("worst-nemotron-long").is_none());
        assert!(resolve_downloadable_model_spec("../escape").is_none());
    }

    #[test]
    fn policy_blocks_local_only_anon_cloud_and_offline_before_any_socket() {
        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let payload = test_payload();
        let (base_url, hits, stop) = spawn_loopback_http_server(payload.clone(), None, false);
        let dir = tempfile::tempdir().expect("tempdir");
        let spec = make_test_spec("policy-test", payload.len() as u64, TEST_PAYLOAD_SHA256);

        for (profile, offline) in [
            (SecurityProfile::LocalOnly, false),
            (SecurityProfile::AnonCloud, false),
            (SecurityProfile::PrivateCloud, true),
        ] {
            let req = ModelDownloadRequest {
                catalog_key: spec.id.clone(),
                display_name: spec.display_name.clone(),
                spec: spec.clone(),
                models_dir: dir.path().join("models"),
                base_url: base_url.clone(),
                reuse_roots: Vec::new(),
                parallel_threshold: u64::MAX,
                security_profile: profile,
                offline_session_enforced: offline,
            };
            let res = spawn_model_download(&bridge, 1, req);
            assert!(matches!(
                res,
                Err(ModelDownloadStartError::PolicyBlocked(_))
            ));
        }

        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn real_download_reports_observed_progress_sha256_receipt_and_installed_status() {
        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let payload = test_payload();
        let (base_url, hits, stop) = spawn_loopback_http_server(payload.clone(), None, false);
        let dir = tempfile::tempdir().expect("tempdir");
        let models_dir = dir.path().join("models");
        let spec = make_test_spec("live-verified", payload.len() as u64, TEST_PAYLOAD_SHA256);

        let req = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec,
            models_dir: models_dir.clone(),
            base_url,
            reuse_roots: Vec::new(),
            parallel_threshold: u64::MAX,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };

        let (mut active, rx) = spawn_model_download(&bridge, 7, req).expect("spawn");
        let mut progress_events = Vec::new();
        let mut finished = None;
        while let Ok(ev) = rx.recv_blocking() {
            match ev {
                ModelDownloadEvent::Progress(p) => progress_events.push(p),
                ModelDownloadEvent::Finished(out) => {
                    active.mark_finished();
                    finished = Some(*out);
                    break;
                }
            }
        }

        assert!(hits.load(Ordering::SeqCst) >= 1);
        assert!(!progress_events.is_empty());
        assert_eq!(
            progress_events.last().unwrap().overall_bytes_downloaded,
            payload.len() as u64
        );
        let Some(ModelDownloadOutcome::Completed { receipt, status }) = finished else {
            panic!("expected Completed outcome, got {finished:?}");
        };
        assert!(status.installed);
        assert_eq!(status.installed_bytes, payload.len() as u64);
        assert!(status.weights_path.is_some());
        assert_eq!(receipt.total_bytes, payload.len() as u64);
        assert_eq!(receipt.files.len(), 1);
        assert_eq!(
            std::fs::read(models_dir.join("live-verified/weights.gguf")).expect("weights file"),
            payload
        );
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn checksum_mismatch_fails_honestly_and_leaves_model_uninstalled() {
        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let payload = test_payload();
        let (base_url, _, stop) = spawn_loopback_http_server(payload.clone(), None, false);
        let dir = tempfile::tempdir().expect("tempdir");
        let models_dir = dir.path().join("models");
        let wrong_sha = "0".repeat(64);
        let spec = make_test_spec("tampered-model", payload.len() as u64, &wrong_sha);

        let req = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec,
            models_dir: models_dir.clone(),
            base_url,
            reuse_roots: Vec::new(),
            parallel_threshold: u64::MAX,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };

        let (mut active, rx) = spawn_model_download(&bridge, 2, req).expect("spawn");
        let mut finished = None;
        while let Ok(ev) = rx.recv_blocking() {
            if let ModelDownloadEvent::Finished(out) = ev {
                active.mark_finished();
                finished = Some(*out);
                break;
            }
        }

        let Some(ModelDownloadOutcome::Failed {
            kind,
            message,
            detail,
            status,
        }) = finished
        else {
            panic!("expected Failed outcome, got {finished:?}");
        };
        assert_eq!(kind, ModelDownloadFailureKind::ChecksumMismatch);
        assert!(detail.contains("ChecksumMismatch"));
        assert!(!status.installed);
        assert!(message.contains("didn't match") || message.contains("verification"));
        assert!(!models_dir.join("tampered-model/weights.gguf").exists());
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn cooperative_cancel_stops_active_stream_and_reports_real_partial_bytes() {
        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let payload = test_payload();
        let (base_url, _, stop) =
            spawn_loopback_http_server(payload.clone(), Some(Duration::from_millis(12)), false);
        let dir = tempfile::tempdir().expect("tempdir");
        let models_dir = dir.path().join("models");
        let spec = make_test_spec(
            "cancel-midstream",
            payload.len() as u64,
            TEST_PAYLOAD_SHA256,
        );

        let req = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec,
            models_dir,
            base_url,
            reuse_roots: Vec::new(),
            parallel_threshold: u64::MAX,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };

        let (mut active, rx) = spawn_model_download(&bridge, 3, req).expect("spawn");
        let mut cancelled = false;
        let mut finished = None;
        while let Ok(ev) = rx.recv_blocking() {
            match ev {
                ModelDownloadEvent::Progress(p) if !cancelled && p.overall_bytes_downloaded > 0 => {
                    active.request_cancel();
                    cancelled = true;
                }
                ModelDownloadEvent::Progress(_) => {}
                ModelDownloadEvent::Finished(out) => {
                    active.mark_finished();
                    finished = Some(*out);
                    break;
                }
            }
        }

        assert!(
            cancelled,
            "expected at least one real progress tick before cancel"
        );
        let Some(ModelDownloadOutcome::Cancelled { status }) = finished else {
            panic!("expected Cancelled outcome, got {finished:?}");
        };
        assert!(!status.installed);
        assert!(status.has_partials);
        assert!(status.partial_bytes > 0);
        assert!(status.partial_bytes < payload.len() as u64);
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn hard_abort_tears_down_hung_connect_immediately_without_hanging() {
        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let payload = test_payload();
        let (base_url, hits, stop) = spawn_loopback_http_server(payload.clone(), None, true);
        let dir = tempfile::tempdir().expect("tempdir");
        let spec = make_test_spec("hung-server", payload.len() as u64, TEST_PAYLOAD_SHA256);

        let req = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec,
            models_dir: dir.path().join("models"),
            base_url,
            reuse_roots: Vec::new(),
            parallel_threshold: u64::MAX,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };

        let (mut active, rx) = spawn_model_download(&bridge, 4, req).expect("spawn");
        let deadline = Instant::now() + Duration::from_secs(2);
        while hits.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(hits.load(Ordering::SeqCst) >= 1);

        active.cancel_and_abort();
        // Aborting the Tokio task drops the sender immediately so recv finishes promptly.
        let recv_res = rx.recv_blocking();
        assert!(recv_res.is_err());
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn readonly_disk_scan_is_side_effect_free_on_missing_dir() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("does-not-exist/models");
        let scanned = scan_local_models_dir_readonly(&missing);
        assert!(scanned.is_empty());
        assert!(!missing.exists());
    }

    fn spawn_loopback_range_server(
        files: std::collections::HashMap<String, Vec<u8>>,
        chunk_delay: Option<Duration>,
        slow_suffix: Option<&'static str>,
    ) -> (String, Arc<AtomicUsize>, Arc<AtomicBool>) {
        spawn_loopback_range_server_gated(files, chunk_delay, slow_suffix, None)
    }

    fn spawn_loopback_range_server_gated(
        files: std::collections::HashMap<String, Vec<u8>>,
        chunk_delay: Option<Duration>,
        slow_suffix: Option<&'static str>,
        slow_gate: Option<Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>>,
    ) -> (String, Arc<AtomicUsize>, Arc<AtomicBool>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind range loopback");
        let addr = listener.local_addr().expect("local addr");
        listener.set_nonblocking(true).expect("nonblocking");
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let hits_bg = Arc::clone(&hits);
        let stop_bg = Arc::clone(&stop);

        std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        hits_bg.fetch_add(1, Ordering::SeqCst);
                        let files_c = files.clone();
                        let stop_conn = Arc::clone(&stop_bg);
                        let gate_conn = slow_gate.clone();
                        std::thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                            let req = read_http_request_headers(&mut stream);
                            let first = req.lines().next().unwrap_or("");
                            let mut parts = first.split_whitespace();
                            let method = parts.next().unwrap_or("GET");
                            let target = parts.next().unwrap_or("/");
                            let fname = target.rsplit('/').next().unwrap_or("");
                            let Some(body) = files_c.get(fname) else {
                                let _ = stream.write_all(
                                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                );
                                return;
                            };
                            if method == "HEAD" {
                                let hdr = format!(
                                    "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                );
                                let _ = stream.write_all(hdr.as_bytes());
                                let _ = stream.flush();
                                return;
                            }
                            let is_slow = slow_suffix.is_none_or(|suf| fname.ends_with(suf));
                            let delay = if is_slow { chunk_delay } else { None };
                            if let Some(rline) = req
                                .lines()
                                .find(|l| l.to_ascii_lowercase().starts_with("range: bytes="))
                                && let Some((_, spec)) = rline.split_once('=')
                                && let Some((s, e)) = spec.trim().split_once('-')
                                && let Ok(start) = s.parse::<usize>()
                            {
                                let end = if e.is_empty() {
                                    body.len().saturating_sub(1)
                                } else {
                                    e.parse::<usize>()
                                        .unwrap_or(body.len().saturating_sub(1))
                                        .min(body.len().saturating_sub(1))
                                };
                                if start <= end && end < body.len() {
                                    let slice = &body[start..=end];
                                    let hdr = format!(
                                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        body.len(),
                                        slice.len()
                                    );
                                    if stream.write_all(hdr.as_bytes()).is_err() {
                                        return;
                                    }
                                    if let Some(d) = delay {
                                        for chunk in slice.chunks(512) {
                                            if stop_conn.load(Ordering::Relaxed)
                                                || stream.write_all(chunk).is_err()
                                            {
                                                return;
                                            }
                                            let _ = stream.flush();
                                            std::thread::sleep(d);
                                        }
                                    } else {
                                        let _ = stream.write_all(slice);
                                        let _ = stream.flush();
                                    }
                                    return;
                                }
                            }
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            if stream.write_all(hdr.as_bytes()).is_err() {
                                return;
                            }
                            if let Some(d) = delay {
                                for (idx, chunk) in body.chunks(512).enumerate() {
                                    if stop_conn.load(Ordering::Relaxed)
                                        || stream.write_all(chunk).is_err()
                                    {
                                        return;
                                    }
                                    let _ = stream.flush();
                                    if idx == 0
                                        && let Some(ref gate) = gate_conn
                                    {
                                        let (lock, cv) = &**gate;
                                        let deadline =
                                            std::time::Instant::now() + Duration::from_secs(2);
                                        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
                                        while !*g && !stop_conn.load(Ordering::Relaxed) {
                                            let rem = deadline.saturating_duration_since(
                                                std::time::Instant::now(),
                                            );
                                            if rem.is_zero() {
                                                break;
                                            }
                                            let (ng, _) = cv
                                                .wait_timeout(g, rem)
                                                .unwrap_or_else(|e| e.into_inner());
                                            g = ng;
                                        }
                                    }
                                    std::thread::sleep(d);
                                }
                            } else {
                                let _ = stream.write_all(body);
                                let _ = stream.flush();
                            }
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        (format!("http://{addr}"), hits, stop)
    }

    #[test]
    fn parallel_8way_range_cancel_preserves_checkpoint_and_resumes_to_verified_receipt() {
        const PARALLEL_SHA: &str =
            "e32d92510f7e1c6acbf14afec28643fb51ef2a877202d3f1d73105425891775d";

        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let payload: Vec<u8> = (0..65_536u32)
            .map(|i| (i.wrapping_mul(37) & 0xff) as u8)
            .collect();
        let sha = PARALLEL_SHA;
        let mut files = std::collections::HashMap::new();
        files.insert("weights.gguf".to_owned(), payload.clone());

        let (slow_url, slow_hits, stop_slow) =
            spawn_loopback_range_server(files.clone(), Some(Duration::from_millis(25)), None);
        let dir = tempfile::tempdir().expect("tempdir");
        let models_dir = dir.path().join("models");
        let spec = make_test_spec("parallel-resume", payload.len() as u64, sha);

        // Phase 1: Start 8-way parallel Range download (threshold 4096 < 65536) and cancel mid-way.
        let req1 = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec: spec.clone(),
            models_dir: models_dir.clone(),
            base_url: slow_url,
            reuse_roots: Vec::new(),
            parallel_threshold: 4_096,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };
        let (mut active1, rx1) = spawn_model_download(&bridge, 10, req1).expect("spawn 1");
        let mut requested_cancel = false;
        let mut outcome1 = None;
        while let Ok(ev) = rx1.recv_blocking() {
            match ev {
                ModelDownloadEvent::Progress(p)
                    if !requested_cancel && p.overall_bytes_downloaded > 0 =>
                {
                    active1.request_cancel();
                    requested_cancel = true;
                }
                ModelDownloadEvent::Progress(_) => {}
                ModelDownloadEvent::Finished(out) => {
                    active1.mark_finished();
                    outcome1 = Some(*out);
                    break;
                }
            }
        }
        assert!(
            requested_cancel,
            "expected live parallel Range bytes before cancel"
        );
        assert!(
            slow_hits.load(Ordering::SeqCst) >= 2,
            "expected HEAD + parallel Range requests"
        );
        let Some(ModelDownloadOutcome::Cancelled { status: st1 }) = outcome1 else {
            panic!("expected Cancelled outcome, got {outcome1:?}");
        };
        assert!(!st1.installed);
        assert!(st1.has_partials);
        assert!(st1.partial_bytes > 0 && st1.partial_bytes < payload.len() as u64);
        assert!(
            models_dir
                .join("parallel-resume/weights.gguf.part.json")
                .is_file(),
            "parallel checkpoint .part.json must be preserved on cooperative cancel"
        );
        stop_slow.store(true, Ordering::Relaxed);

        // Phase 2: Resume from saved .part.json checkpoint against fast Range server.
        let (fast_url, _, stop_fast) = spawn_loopback_range_server(files, None, None);
        let req2 = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec,
            models_dir: models_dir.clone(),
            base_url: fast_url,
            reuse_roots: Vec::new(),
            parallel_threshold: 4_096,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };
        let (mut active2, rx2) = spawn_model_download(&bridge, 11, req2).expect("spawn 2");
        let mut outcome2 = None;
        while let Ok(ev) = rx2.recv_blocking() {
            if let ModelDownloadEvent::Finished(out) = ev {
                active2.mark_finished();
                outcome2 = Some(*out);
                break;
            }
        }
        let Some(ModelDownloadOutcome::Completed {
            receipt,
            status: st2,
        }) = outcome2
        else {
            panic!("expected Completed outcome on resume, got {outcome2:?}");
        };
        assert!(st2.installed);
        assert!(!st2.has_partials);
        assert_eq!(st2.installed_bytes, payload.len() as u64);
        assert_eq!(receipt.total_bytes, payload.len() as u64);
        assert_eq!(
            std::fs::read(models_dir.join("parallel-resume/weights.gguf")).expect("resumed file"),
            payload
        );
        assert!(
            !models_dir
                .join("parallel-resume/weights.gguf.part.json")
                .exists()
        );
        stop_fast.store(true, Ordering::Relaxed);
    }

    #[test]
    fn multi_file_cancel_after_first_file_reports_installed_bytes_and_resumes_second_file() {
        const F1_SHA: &str = "84192c39e5867635295ee1d7b92588ae67c4e0cdb716dd8244b8965c0cb6744a";
        const F2_SHA: &str = "5590f967d3a47d3d9d9418e76ac919ab33c683284ed43fce7fb2e148f4e2ee7d";

        let bridge = RuntimeBridge::new().expect("runtime bridge");
        let f1_bytes = b"file-one-verified-weights-payload-".repeat(256);
        let f2_bytes = b"file-two-mmproj-projector-payload-".repeat(256);
        let mut files_map = std::collections::HashMap::new();
        files_map.insert("weights.gguf".to_owned(), f1_bytes.clone());
        files_map.insert("mmproj.gguf".to_owned(), f2_bytes.clone());

        let slow_gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let (slow_f2_url, _, stop_slow) = spawn_loopback_range_server_gated(
            files_map.clone(),
            Some(Duration::from_millis(20)),
            Some("mmproj.gguf"),
            Some(Arc::clone(&slow_gate)),
        );
        let dir = tempfile::tempdir().expect("tempdir");
        let models_dir = dir.path().join("models");
        let mut spec = make_test_spec("multi-file-model", f1_bytes.len() as u64, F1_SHA);
        spec.total_bytes = (f1_bytes.len() + f2_bytes.len()) as u64;
        spec.has_mmproj = true;
        spec.files.push(ModelFileSpec {
            path: "mmproj.gguf".into(),
            remote_path: "mmproj.gguf".into(),
            source_repo: "regents/test-model".into(),
            source_revision: "deadbeef0123456789abcdef0123456789abcdef".into(),
            size: f2_bytes.len() as u64,
            sha256: F2_SHA.into(),
        });

        let req1 = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec: spec.clone(),
            models_dir: models_dir.clone(),
            base_url: slow_f2_url,
            reuse_roots: Vec::new(),
            parallel_threshold: u64::MAX,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };
        let (mut active1, rx1) = spawn_model_download(&bridge, 20, req1).expect("spawn multi 1");
        let mut cancelled = false;
        let mut out1 = None;
        while let Ok(ev) = rx1.recv_blocking() {
            match ev {
                // The last byte of file one arrives before verification and rename.
                ModelDownloadEvent::Progress(p) if !cancelled && p.file_index == 1 => {
                    active1.request_cancel();
                    cancelled = true;
                    let (lock, cv) = &*slow_gate;
                    *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
                    cv.notify_all();
                }
                ModelDownloadEvent::Progress(_) => {}
                ModelDownloadEvent::Finished(out) => {
                    active1.mark_finished();
                    out1 = Some(*out);
                    break;
                }
            }
        }
        stop_slow.store(true, Ordering::Relaxed);
        let (lock, cv) = &*slow_gate;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cv.notify_all();
        assert!(cancelled, "expected cancel during file 2, got {out1:?}");
        let Some(ModelDownloadOutcome::Cancelled { status: st1 }) = out1 else {
            panic!("expected Cancelled outcome on multi-file, got {out1:?}");
        };
        assert!(!st1.installed);
        assert_eq!(st1.installed_bytes, f1_bytes.len() as u64);
        stop_slow.store(true, Ordering::Relaxed);

        // Resume: file 1 is already verified in-place, only file 2 finishes.
        let (fast_url, _, stop_fast) = spawn_loopback_range_server(files_map, None, None);
        let req2 = ModelDownloadRequest {
            catalog_key: spec.id.clone(),
            display_name: spec.display_name.clone(),
            spec,
            models_dir: models_dir.clone(),
            base_url: fast_url,
            reuse_roots: Vec::new(),
            parallel_threshold: u64::MAX,
            security_profile: SecurityProfile::PrivateCloud,
            offline_session_enforced: false,
        };
        let (mut active2, rx2) = spawn_model_download(&bridge, 21, req2).expect("spawn multi 2");
        let mut out2 = None;
        while let Ok(ev) = rx2.recv_blocking() {
            if let ModelDownloadEvent::Finished(out) = ev {
                active2.mark_finished();
                out2 = Some(*out);
                break;
            }
        }
        let Some(ModelDownloadOutcome::Completed {
            receipt,
            status: st2,
        }) = out2
        else {
            panic!("expected Completed outcome on multi-file resume, got {out2:?}");
        };
        assert!(st2.installed);
        assert_eq!(receipt.files.len(), 2);
        assert_eq!(
            st2.installed_bytes,
            (f1_bytes.len() + f2_bytes.len()) as u64
        );
        assert!(st2.weights_path.is_some());
        assert!(st2.mmproj_path.is_some());
        stop_fast.store(true, Ordering::Relaxed);
    }

    #[test]
    fn classify_download_outcome_preserves_failure_and_detail_without_blanket_cancel_remap() {
        let dir = tempfile::tempdir().expect("tempdir");
        let spec = make_test_spec("diag-model", 16, TEST_PAYLOAD_SHA256);
        let status = inspect_model_on_disk(dir.path(), spec);
        let out = classify_download_outcome(
            Err(ModelError::Download {
                path: "weights.gguf".into(),
                detail: "HTTP 500 upstream".into(),
            }),
            status.clone(),
        );
        let ModelDownloadOutcome::Failed {
            kind,
            message,
            detail,
            ..
        } = out
        else {
            panic!("expected Failed outcome, got {out:?}");
        };
        assert_eq!(kind, ModelDownloadFailureKind::Download);
        assert!(message.contains("download stopped"));
        assert!(detail.contains("HTTP 500 upstream"));

        let cancelled = classify_download_outcome(Err(ModelError::Cancelled), status);
        assert!(matches!(cancelled, ModelDownloadOutcome::Cancelled { .. }));
    }
}
