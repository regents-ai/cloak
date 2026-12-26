//! Permissioned macOS Local Access domain:
//! - Persisted per-source Calendar, Reminders, and Contacts opt-in (`local-access.json`)
//! - Strictly local-only personal data context builder (never included in cloud routes)
//! - Quick Bar local folder RAG search over non-revoked approved project folders
//! - Apple Foundation Models (on-device) status, preference toggle, and verified helper runner

use crate::domains::host_fs_ops::is_non_symlink_executable;
use crate::service::{
    DesktopService, ServiceError, ServiceEvent, ServiceEventKind, broadcast_event,
};
use cloak_core::rag::{LocalFolderRagIndex, verify_passage};
use cloak_core::sidecar_integrity::{locate_installed_sidecar, verify_sidecar_before_spawn};
use cloak_core::storage::{read_bounded_regular_file_if_present, write_owner_only_atomically};
use cloak_platform::{
    APPLE_FOUNDATION_DISPLAY_LABEL, AppleFoundationStatus, PersonalDataSource,
    PersonalDataStatuses, fetch_matching_contact_lines, fetch_open_reminder_lines,
    fetch_upcoming_calendar_lines, personal_data_statuses, probe_apple_foundation_status,
    request_personal_data_access,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command as AsyncCommand;

pub const LOCAL_ACCESS_SETTINGS_FILE: &str = "local-access.json";
const MAX_LOCAL_ACCESS_SETTINGS_BYTES: u64 = 64 * 1024;
const MAX_QUICK_BAR_RAG_CHARS: usize = 2_800;

/// Serializes read-modify-write access to `local-access.json` so independent Calendar,
/// Reminders, Contacts, and Apple Foundation Models toggles never clobber sibling fields.
/// Never held across blocking macOS permission dialogs or helper subprocess probes.
static LOCAL_ACCESS_IO_LOCK: Mutex<()> = Mutex::new(());
static LOCAL_ACCESS_WRITE_SEQ: AtomicU64 = AtomicU64::new(1);
static CACHED_APPLE_FM_READY: Mutex<Option<(PathBuf, u64, u64, bool)>> = Mutex::new(None);

fn locked_local_access_snapshot() -> LocalAccessSnapshot {
    LocalAccessSnapshot {
        settings: LocalAccessSettings::default(),
        statuses: PersonalDataStatuses::default(),
        apple_foundation_status: AppleFoundationStatus::Unavailable {
            detail: "Unlock Cloak to inspect or change Local Access.".into(),
        },
        apple_foundation_ready: false,
    }
}

// The live app can also read its own profile through the host projection.
fn inspecting_external_profile(g: &crate::service::ServiceInner) -> bool {
    g.readonly_host_dir
        .as_deref()
        .is_some_and(|host| Some(host) != g.db_path.parent())
}

fn data_dir_from_inner(g: &crate::service::ServiceInner) -> PathBuf {
    g.db_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| g.workspace_agent.workspace_root.clone())
}

fn set_cached_apple_fm_ready(data_dir: &Path, service_gen: u64, write_seq: u64, ready: bool) {
    if let Ok(mut slot) = CACHED_APPLE_FM_READY.lock() {
        *slot = Some((data_dir.to_path_buf(), service_gen, write_seq, ready));
    }
}

/// Persisted Local Access preferences stored atomically in `<data_dir>/local-access.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalAccessSettings {
    #[serde(default)]
    pub use_calendar: bool,
    #[serde(default)]
    pub use_reminders: bool,
    #[serde(default)]
    pub use_contacts: bool,
    #[serde(default)]
    pub use_apple_foundation_models: bool,
}

impl LocalAccessSettings {
    pub const fn is_source_enabled(&self, source: PersonalDataSource) -> bool {
        match source {
            PersonalDataSource::Calendar => self.use_calendar,
            PersonalDataSource::Reminders => self.use_reminders,
            PersonalDataSource::Contacts => self.use_contacts,
        }
    }

    pub fn set_source_enabled(&mut self, source: PersonalDataSource, enabled: bool) {
        match source {
            PersonalDataSource::Calendar => self.use_calendar = enabled,
            PersonalDataSource::Reminders => self.use_reminders = enabled,
            PersonalDataSource::Contacts => self.use_contacts = enabled,
        }
    }

    pub const fn any_personal_data_enabled(&self) -> bool {
        self.use_calendar || self.use_reminders || self.use_contacts
    }
}

/// Combined read-only Local Access snapshot returned to the desktop UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalAccessSnapshot {
    pub settings: LocalAccessSettings,
    pub statuses: PersonalDataStatuses,
    pub apple_foundation_status: AppleFoundationStatus,
    pub apple_foundation_ready: bool,
}

fn load_local_access_settings(data_dir: &Path) -> LocalAccessSettings {
    let path = data_dir.join(LOCAL_ACCESS_SETTINGS_FILE);
    read_bounded_regular_file_if_present(
        &path,
        MAX_LOCAL_ACCESS_SETTINGS_BYTES,
        "local-access.json",
    )
    .ok()
    .flatten()
    .and_then(|raw| serde_json::from_slice(&raw).ok())
    .unwrap_or_default()
}

fn save_local_access_settings(
    data_dir: &Path,
    settings: &LocalAccessSettings,
) -> Result<(), String> {
    let path = data_dir.join(LOCAL_ACCESS_SETTINGS_FILE);
    let bytes = serde_json::to_vec_pretty(settings)
        .map_err(|e| format!("Could not encode local-access.json: {e}"))?;
    write_owner_only_atomically(&path, &bytes)
        .map_err(|e| format!("Could not save local-access.json: {e}"))
}

/// Locates and verifies the optional signed `cloak-apple-fm` macOS helper binary.
pub(crate) fn locate_verified_apple_fm_helper(data_dir: Option<&Path>) -> Option<PathBuf> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return None;
    }
    let bin = "cloak-apple-fm";
    let candidate = if let Some(p) = cloak_core::env_override_binary("CLOAK_APPLE_FM_BIN")
        && is_non_symlink_executable(&p)
    {
        Some(p)
    } else if cfg!(debug_assertions)
        && let Some(in_data) = data_dir.map(|d| d.join("bin").join(bin))
        && is_non_symlink_executable(&in_data)
    {
        Some(in_data)
    } else {
        locate_installed_sidecar(
            "CLOAK_APPLE_FM_BIN",
            &[bin],
            &["../Helpers", "../MacOS", ""],
            &[""],
            &[],
            false,
        )
        .filter(|p| is_non_symlink_executable(p))
    }?;
    verify_sidecar_before_spawn(&candidate).ok()?;
    Some(candidate)
}

/// Executes a single cancellable on-device Apple Foundation Models turn via verified
/// `cloak-apple-fm --answer`. Never touches the network and never falls back to another model.
pub(crate) async fn run_apple_foundation_answer(
    helper_path: &Path,
    instructions: &str,
    prompt: &str,
    cancel: &crate::domains::workspace_agent::runtime::ActiveRunCancel,
    mut on_delta: impl FnMut(&str),
) -> Result<String, (bool, String)> {
    if cancel.is_cancelled() {
        return Err((false, "Stopped before sending.".into()));
    }
    let payload = serde_json::to_vec(&json!({
        "instructions": instructions,
        "prompt": prompt,
    }))
    .map_err(|e| {
        (
            false,
            format!("Could not encode Apple Intelligence request: {e}"),
        )
    })?;

    let mut cmd = AsyncCommand::new(helper_path);
    cmd.arg("--answer")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| {
        (
            false,
            format!("Could not start {APPLE_FOUNDATION_DISPLAY_LABEL}: {e}"),
        )
    })?;

    if let Some(mut stdin) = child.stdin.take() {
        if let Err(err) = stdin.write_all(&payload).await {
            let _ = child.kill().await;
            return Err((
                false,
                format!("Could not send prompt to {APPLE_FOUNDATION_DISPLAY_LABEL}: {err}"),
            ));
        }
        let _ = stdin.shutdown().await;
    }

    let stdout = child.stdout.take().ok_or_else(|| {
        (
            false,
            format!("{APPLE_FOUNDATION_DISPLAY_LABEL} closed stdout unexpectedly."),
        )
    })?;
    let mut lines = BufReader::new(stdout).lines();
    let mut assembled = String::new();
    let mut emitted_any = false;
    let mut helper_error: Option<String> = None;

    loop {
        let next_line = tokio::select! {
            biased;
            () = cancel.wait_cancelled() => {
                let _ = child.kill().await;
                return Err((emitted_any, "Stopped.".into()));
            }
            line = lines.next_line() => line,
        };
        match next_line {
            Ok(Some(line)) => {
                if let Some(chunk) = line.strip_prefix("DELTA:") {
                    let decoded: String =
                        serde_json::from_str(chunk.trim()).unwrap_or_else(|_| chunk.to_owned());
                    if !decoded.is_empty() {
                        emitted_any = true;
                        assembled.push_str(&decoded);
                        on_delta(&decoded);
                    }
                } else if let Some(final_raw) = line.strip_prefix("FINAL:") {
                    let decoded: String = serde_json::from_str(final_raw.trim())
                        .unwrap_or_else(|_| final_raw.trim().to_owned());
                    if !emitted_any && !decoded.is_empty() {
                        emitted_any = true;
                        on_delta(&decoded);
                    }
                    if !decoded.is_empty() {
                        assembled = decoded;
                    }
                } else if let Some(err_raw) = line.strip_prefix("ERROR:") {
                    let decoded: String = serde_json::from_str(err_raw.trim())
                        .unwrap_or_else(|_| err_raw.trim().to_owned());
                    helper_error = Some(decoded);
                }
            }
            Ok(None) => break,
            Err(err) => {
                let _ = child.kill().await;
                return Err((
                    emitted_any,
                    format!("Interrupted reading {APPLE_FOUNDATION_DISPLAY_LABEL}: {err}"),
                ));
            }
        }
    }

    let output = child.wait_with_output().await.map_err(|e| {
        (
            emitted_any,
            format!("{APPLE_FOUNDATION_DISPLAY_LABEL} exit check failed: {e}"),
        )
    })?;
    if let Some(err) = helper_error {
        return Err((emitted_any, err));
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let msg = if stderr.is_empty() {
            format!(
                "{APPLE_FOUNDATION_DISPLAY_LABEL} exited with status {:?}.",
                output.status.code()
            )
        } else {
            stderr
        };
        return Err((emitted_any, msg));
    }
    let trimmed = assembled.trim().to_owned();
    if trimmed.is_empty() {
        return Err((
            emitted_any,
            format!("{APPLE_FOUNDATION_DISPLAY_LABEL} returned an empty reply."),
        ));
    }
    Ok(trimmed)
}

impl DesktopService {
    /// Reads persisted Local Access settings from `<data_dir>/local-access.json` without
    /// mutating state (side-effect free read). Returns defaults while Cloak is locked.
    pub fn local_access_settings(&self) -> LocalAccessSettings {
        let data_dir = {
            let g = self.lock_inner();
            if g.meta.locked {
                return LocalAccessSettings::default();
            }
            data_dir_from_inner(&g)
        };
        let _io = LOCAL_ACCESS_IO_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        load_local_access_settings(&data_dir)
    }

    /// Pure in-memory readiness projection for shell surfaces (e.g. widget snapshots) with zero
    /// disk, network, or subprocess side effects. Never returns `true` while locked or when the
    /// cached probe belongs to an older session generation or superseded settings write.
    pub fn cached_apple_foundation_ready(&self) -> bool {
        let (service_gen, data_dir) = {
            let g = self.lock_inner();
            if g.meta.locked {
                return false;
            }
            (g.meta.service_generation, data_dir_from_inner(&g))
        };
        let live_seq = LOCAL_ACCESS_WRITE_SEQ.load(Ordering::Acquire);
        CACHED_APPLE_FM_READY
            .lock()
            .ok()
            .and_then(|slot| {
                slot.as_ref().map(|(dir, sgen, seq, ready)| {
                    *ready && *sgen == service_gen && *seq == live_seq && dir == &data_dir
                })
            })
            .unwrap_or(false)
    }

    /// Reads live macOS TCC permission statuses and Apple Foundation Models readiness strictly
    /// side-effect free (zero disk writes, zero network calls). Returns a locked placeholder
    /// without touching disk or spawning helpers while Cloak is locked.
    pub fn local_access_snapshot(&self) -> LocalAccessSnapshot {
        self.local_access_snapshot_versioned().1
    }

    /// Like [`Self::local_access_snapshot`], also returning the monotonic settings sequence so
    /// concurrent UI actions never overwrite a fresher toggle with an older snapshot.
    pub fn local_access_snapshot_versioned(&self) -> (u64, LocalAccessSnapshot) {
        let (start_gen, data_dir) = {
            let g = self.lock_inner();
            if g.meta.locked {
                return (0, locked_local_access_snapshot());
            }
            (g.meta.service_generation, data_dir_from_inner(&g))
        };
        let (write_seq, settings) = {
            let _io = LOCAL_ACCESS_IO_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let seq = LOCAL_ACCESS_WRITE_SEQ.load(Ordering::Acquire);
            (seq, load_local_access_settings(&data_dir))
        };
        let statuses = personal_data_statuses();
        let helper = locate_verified_apple_fm_helper(Some(&data_dir));
        let apple_status = probe_apple_foundation_status(helper.as_deref());
        {
            let g = self.lock_inner();
            if g.meta.locked || g.meta.service_generation != start_gen {
                return (0, locked_local_access_snapshot());
            }
        }
        let apple_ready = settings.use_apple_foundation_models && apple_status.is_available();
        if LOCAL_ACCESS_WRITE_SEQ.load(Ordering::Acquire) == write_seq {
            set_cached_apple_fm_ready(&data_dir, start_gen, write_seq, apple_ready);
        }
        (
            write_seq,
            LocalAccessSnapshot {
                settings,
                statuses,
                apple_foundation_status: apple_status,
                apple_foundation_ready: apple_ready,
            },
        )
    }

    /// Enables or revokes a single Personal Data source (Calendar, Reminders, or Contacts).
    /// Enabling requests OS permission first and persists `true` ONLY if macOS granted access.
    /// Disabling immediately persists `false` without prompting macOS.
    pub fn set_local_access_source_enabled(
        &self,
        source: PersonalDataSource,
        enabled: bool,
    ) -> Result<LocalAccessSnapshot, ServiceError> {
        let (start_gen, data_dir) = {
            let g = self.lock_inner();
            if g.meta.locked {
                return Err(ServiceError::ExecutionBlocked(
                    "Unlock Cloak before changing Local Access permissions.".into(),
                ));
            }
            if inspecting_external_profile(&g) {
                return Err(ServiceError::ExecutionBlocked(
                    "Local Access settings are read-only while inspecting an external profile."
                        .into(),
                ));
            }
            (g.meta.service_generation, data_dir_from_inner(&g))
        };
        let granted = if enabled {
            request_personal_data_access(source)
        } else {
            false
        };
        {
            let _io = LOCAL_ACCESS_IO_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            {
                let g = self.lock_inner();
                if g.meta.locked
                    || g.meta.service_generation != start_gen
                    || inspecting_external_profile(&g)
                {
                    return Err(ServiceError::ExecutionBlocked(
                        "Session locked or changed before Local Access update completed.".into(),
                    ));
                }
            }
            let mut settings = load_local_access_settings(&data_dir);
            settings.set_source_enabled(source, enabled && granted);
            save_local_access_settings(&data_dir, &settings)
                .map_err(ServiceError::ExecutionBlocked)?;
            let new_seq = LOCAL_ACCESS_WRITE_SEQ.fetch_add(1, Ordering::AcqRel) + 1;
            if let Ok(mut slot) = CACHED_APPLE_FM_READY.lock()
                && let Some((dir, sgen, seq, _)) = slot.as_mut()
                && dir == &data_dir
                && *sgen == start_gen
            {
                *seq = new_seq;
            }
        }

        {
            let mut g = self.lock_inner();
            if !g.meta.locked && g.meta.service_generation == start_gen {
                let state_word = if enabled && granted {
                    "enabled"
                } else if enabled {
                    "denied by macOS"
                } else {
                    "turned off"
                };
                let seq = g.next_event_seq;
                g.next_event_seq = g.next_event_seq.saturating_add(1);
                let event = ServiceEvent {
                    seq,
                    service_generation: g.meta.service_generation,
                    kind: ServiceEventKind::AgentHomeUpdated {
                        announcement: format!("Local Access {} {state_word}.", source.title()),
                    },
                };
                broadcast_event(&mut g, event);
            }
        }

        if enabled && !granted {
            return Err(ServiceError::ExecutionBlocked(format!(
                "{} permission was not granted by macOS. Enable {} in System Settings → Privacy & Security.",
                source.title(),
                source.title()
            )));
        }
        Ok(self.local_access_snapshot())
    }

    /// Persists whether Apple Foundation Models may be used for on-device local answers.
    pub fn set_local_use_apple_foundation_models(
        &self,
        enabled: bool,
    ) -> Result<LocalAccessSnapshot, ServiceError> {
        let (start_gen, data_dir) = {
            let g = self.lock_inner();
            if g.meta.locked {
                return Err(ServiceError::ExecutionBlocked(
                    "Unlock Cloak before changing Local Access settings.".into(),
                ));
            }
            if inspecting_external_profile(&g) {
                return Err(ServiceError::ExecutionBlocked(
                    "Local Access settings are read-only while inspecting an external profile."
                        .into(),
                ));
            }
            (g.meta.service_generation, data_dir_from_inner(&g))
        };
        if enabled {
            let helper = locate_verified_apple_fm_helper(Some(&data_dir));
            let status = probe_apple_foundation_status(helper.as_deref());
            if !status.is_available() {
                return Err(ServiceError::ExecutionBlocked(
                    status.explanation().to_owned(),
                ));
            }
        }
        {
            let _io = LOCAL_ACCESS_IO_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            {
                let g = self.lock_inner();
                if g.meta.locked
                    || g.meta.service_generation != start_gen
                    || inspecting_external_profile(&g)
                {
                    return Err(ServiceError::ExecutionBlocked(
                        "Session locked or changed before Local Access update completed.".into(),
                    ));
                }
            }
            let mut settings = load_local_access_settings(&data_dir);
            settings.use_apple_foundation_models = enabled;
            save_local_access_settings(&data_dir, &settings)
                .map_err(ServiceError::ExecutionBlocked)?;
            let new_seq = LOCAL_ACCESS_WRITE_SEQ.fetch_add(1, Ordering::AcqRel) + 1;
            set_cached_apple_fm_ready(&data_dir, start_gen, new_seq, enabled);
        }
        {
            let mut g = self.lock_inner();
            if !g.meta.locked && g.meta.service_generation == start_gen {
                let state_word = if enabled { "enabled" } else { "turned off" };
                let seq = g.next_event_seq;
                g.next_event_seq = g.next_event_seq.saturating_add(1);
                let event = ServiceEvent {
                    seq,
                    service_generation: g.meta.service_generation,
                    kind: ServiceEventKind::AgentHomeUpdated {
                        announcement: format!("Apple Foundation Models {state_word}."),
                    },
                };
                broadcast_event(&mut g, event);
            }
        }
        Ok(self.local_access_snapshot())
    }

    /// Returns the verified `cloak-apple-fm` helper path iff Cloak is unlocked, the user enabled
    /// Apple Foundation Models, AND live readiness confirms `AppleFoundationStatus::Available`.
    pub(crate) fn active_apple_foundation_helper_off_lock(&self) -> Option<PathBuf> {
        let (start_gen, data_dir) = {
            let g = self.lock_inner();
            if g.meta.locked {
                return None;
            }
            (g.meta.service_generation, data_dir_from_inner(&g))
        };
        let (write_seq, settings) = {
            let _io = LOCAL_ACCESS_IO_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let seq = LOCAL_ACCESS_WRITE_SEQ.load(Ordering::Acquire);
            (seq, load_local_access_settings(&data_dir))
        };
        if !settings.use_apple_foundation_models {
            if LOCAL_ACCESS_WRITE_SEQ.load(Ordering::Acquire) == write_seq {
                set_cached_apple_fm_ready(&data_dir, start_gen, write_seq, false);
            }
            return None;
        }
        let helper = locate_verified_apple_fm_helper(Some(&data_dir))?;
        let ready = probe_apple_foundation_status(Some(&helper)).is_available();
        {
            let g = self.lock_inner();
            if g.meta.locked || g.meta.service_generation != start_gen {
                return None;
            }
        }
        if LOCAL_ACCESS_WRITE_SEQ.load(Ordering::Acquire) == write_seq {
            set_cached_apple_fm_ready(&data_dir, start_gen, write_seq, ready);
        }
        ready.then_some(helper)
    }

    /// Builds the strictly local-only Personal Data context block for enabled & OS-authorized
    /// sources (Calendar, Reminders, Contacts). Runs OFF-LOCK and returns `None` if locked,
    /// disabled, revoked, or when `exclude_personal` is true.
    pub(crate) fn build_local_personal_data_context_off_lock(
        &self,
        prompt: &str,
        exclude_personal: bool,
    ) -> Option<String> {
        if exclude_personal {
            return None;
        }
        let (start_gen, data_dir) = {
            let g = self.lock_inner();
            if g.meta.locked {
                return None;
            }
            (g.meta.service_generation, data_dir_from_inner(&g))
        };
        let settings = {
            let _io = LOCAL_ACCESS_IO_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            load_local_access_settings(&data_dir)
        };
        if !settings.any_personal_data_enabled() {
            return None;
        }
        let statuses = personal_data_statuses();
        let mut sections: Vec<String> = Vec::new();
        if settings.use_calendar && statuses.calendar.is_authorized() {
            let lines = fetch_upcoming_calendar_lines(7, 15);
            if !lines.is_empty() {
                sections.push(format!(
                    "## Upcoming Calendar (Next 7 Days)\n{}",
                    lines.join("\n")
                ));
            }
        }
        if settings.use_reminders && statuses.reminders.is_authorized() {
            let lines = fetch_open_reminder_lines(20);
            if !lines.is_empty() {
                sections.push(format!("## Open Reminders\n{}", lines.join("\n")));
            }
        }
        if settings.use_contacts && statuses.contacts.is_authorized() {
            let lines = fetch_matching_contact_lines(prompt, 8);
            if !lines.is_empty() {
                sections.push(format!("## Matching Contacts\n{}", lines.join("\n")));
            }
        }
        if sections.is_empty() {
            return None;
        }
        {
            let g = self.lock_inner();
            if g.meta.locked || g.meta.service_generation != start_gen {
                return None;
            }
        }
        Some(format!(
            "[Local Context — stays strictly on this Mac; use when relevant to answer the user's request]\n\
             {}\n[/Local Context]",
            sections.join("\n\n")
        ))
    }

    /// Searches active non-revoked approved project folders on disk using `LocalFolderRagIndex`
    /// and verifies each passage against live file bytes before injecting into a **local-only**
    /// Quick Bar prompt. Returns `None` when locked, revoked, or no verified hits match.
    pub fn build_quick_bar_local_folder_context(&self, query: &str) -> Option<String> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return None;
        }
        let (start_gen, grants): (u64, Vec<(String, u64, PathBuf)>) = {
            let g = self.lock_inner();
            if g.meta.locked {
                return None;
            }
            let list = g
                .workspace_agent
                .grants
                .iter()
                .filter(|(_, gr)| !gr.revoked && gr.root_path.is_dir())
                .map(|(id, gr)| (id.clone(), gr.generation, gr.root_path.clone()))
                .collect();
            (g.meta.service_generation, list)
        };
        if grants.is_empty() {
            return None;
        }
        let mut verified_hits = Vec::new();
        for (grant_id, grant_gen, root_path) in grants.into_iter().take(6) {
            let Ok(mut idx) = LocalFolderRagIndex::in_memory() else {
                continue;
            };
            let Ok(summary) = idx.add_and_index_folder(&root_path) else {
                continue;
            };
            let Ok(hits) = idx.scoped_search(Some(&summary.id), trimmed, 4) else {
                continue;
            };
            for hit in hits {
                let fresh =
                    verify_passage(&root_path, &hit.relative_path, &hit.citation, &hit.snippet)
                        .unwrap_or(false);
                if fresh {
                    verified_hits.push((grant_id.clone(), grant_gen, hit));
                    if verified_hits.len() >= 4 {
                        break;
                    }
                }
            }
            if verified_hits.len() >= 4 {
                break;
            }
        }
        if verified_hits.is_empty() {
            return None;
        }
        let live_hits: Vec<_> = {
            let g = self.lock_inner();
            if g.meta.locked || g.meta.service_generation != start_gen {
                return None;
            }
            verified_hits
                .into_iter()
                .filter(|(grant_id, grant_gen, _)| {
                    g.workspace_agent
                        .grants
                        .get(grant_id)
                        .is_some_and(|gr| !gr.revoked && gr.generation == *grant_gen)
                })
                .map(|(_, _, hit)| hit)
                .collect()
        };
        if live_hits.is_empty() {
            return None;
        }
        let formatted =
            LocalFolderRagIndex::format_context_block(&live_hits, MAX_QUICK_BAR_RAG_CHARS);
        (!formatted.trim().is_empty()).then_some(formatted)
    }
}
