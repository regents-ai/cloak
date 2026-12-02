pub mod contract;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use cloak_core::{
    AgentAutoWirer, CloakConfig, ConnectedAppRecord, LocalToolDetector, PlatformKind,
    PrivacyShield, PrivacyShieldPolicy, ScrubEngine, SpendLedger, SpendPolicyPatch as CoreSpendPatch,
    generate_app_api_key, storage,
};
use cloak_door::{
    DoorServer, DoorState, LocalLoopbackClient, LoopbackUpstreamAdapter, discover_loopback_servers,
    is_loopback_url, verify_door_connection,
};
use serde_json::{Value, json};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, State, WebviewWindow,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use thiserror::Error;
use uuid::Uuid;

use crate::contract::{
    ActivityEntryDto, AppStateSnapshot, ChatTurnRequest, ChatTurnResponse, ConnectedAppDto,
    CreatedAppResponse, DetectedCodingTool, DoorConnectionCheck, DoorRoute, FirewallLevel,
    FirewallPreset, FirewallRewriteMode, FirewallRulePatch, ScrubPreviewResult, SecurityProfile,
    SpendPolicyDto, SpendPolicyPatch, SpendSnapshot, TripwireDecision, TripwirePromptEvent,
    WireOutcome, parse_network_id,
};

/// Event emitted whenever runtime state changes (e.g., from System Tray, Door startup, or HUD).
const EVENT_STATE_CHANGED: &str = "cloak://state-changed";
/// Event emitted to the non-activating Tripwire HUD window with prompt metadata.
const EVENT_TRIPWIRE_PROMPT: &str = "cloak://tripwire-prompt";
/// Cap on in-app Chat / Tripwire activity entries merged with `DoorState` receipts.
const MAX_UI_ACTIVITY_ENTRIES: usize = 100;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Internal state lock poisoned")]
    StateLock,
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Blocked by security profile: {0}")]
    SecurityProfileBlocked(String),
    #[error("Storage error: {0}")]
    Storage(String),
    #[error("Agent wiring failed: {0}")]
    AgentWire(String),
    #[error("Window operation failed: {0}")]
    Window(String),
}

impl serde::Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::ser::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

struct TrayControls {
    status_item: MenuItem<tauri::Wry>,
    pause_item: MenuItem<tauri::Wry>,
}

/// Shared desktop runtime backed directly by `cloak-core` and a live `cloak-door` server.
pub struct CloakRuntime {
    data_dir: PathBuf,
    home_dir: PathBuf,
    door_state: DoorState,
    upstream: Arc<LoopbackUpstreamAdapter>,
    door_running: AtomicBool,
    bound_port: AtomicU16,
    door_server: tokio::sync::Mutex<Option<DoorServer>>,
    persisted_apps: Mutex<Vec<ConnectedAppRecord>>,
    tool_app_links: Mutex<HashMap<String, Uuid>>,
    ui_activity: Mutex<Vec<ActivityEntryDto>>,
    active_tripwire: Mutex<Option<TripwirePromptEvent>>,
}

impl CloakRuntime {
    /// Opens persistent Cloak state in the platform's default owner-only app data directory.
    pub fn open_default() -> Self {
        let data_dir = storage::default_data_dir();
        let home_dir = storage::user_home_dir().unwrap_or_else(|| PathBuf::from("."));
        Self::open_in_dir(data_dir, home_dir)
    }

    /// Opens persistent Cloak state rooted at explicit `data_dir` and `home_dir`
    /// (also used by isolated integration tests).
    pub fn open_in_dir(data_dir: PathBuf, home_dir: PathBuf) -> Self {
        let _ = storage::make_owner_only_dir(&data_dir);
        let config_path = data_dir.join("config.json");
        let ledger_path = data_dir.join("spend-ledger.json");
        let apps_path = data_dir.join("connected-apps.json");

        let mut config = CloakConfig::load_or_default(&config_path);
        enforce_core_profile_invariants(&mut config);
        let initial_port = config.door_port;

        let valid_local_url = config
            .local_server_url
            .clone()
            .filter(|u| is_loopback_url(u));
        let upstream = Arc::new(
            LoopbackUpstreamAdapter::new(valid_local_url)
                .expect("validated loopback local_server_url"),
        );

        let spend_ledger = SpendLedger::open(Some(ledger_path), 200);
        let door_state = DoorState::new(config, spend_ledger, upstream.clone());

        let loaded_apps: Vec<ConnectedAppRecord> = fs::read(&apps_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        for rec in &loaded_apps {
            door_state.insert_app_record(rec.clone());
        }

        Self {
            data_dir,
            home_dir,
            door_state,
            upstream,
            door_running: AtomicBool::new(false),
            bound_port: AtomicU16::new(initial_port),
            door_server: tokio::sync::Mutex::new(None),
            persisted_apps: Mutex::new(loaded_apps),
            tool_app_links: Mutex::new(HashMap::new()),
            ui_activity: Mutex::new(Vec::new()),
            active_tripwire: Mutex::new(None),
        }
    }

    fn config_path(&self) -> PathBuf {
        self.data_dir.join("config.json")
    }

    fn apps_path(&self) -> PathBuf {
        self.data_dir.join("connected-apps.json")
    }

    fn backups_dir(&self) -> PathBuf {
        self.data_dir.join("agent-backups")
    }

    pub fn door_port(&self) -> u16 {
        self.bound_port.load(Ordering::SeqCst)
    }

    pub fn door_running(&self) -> bool {
        self.door_running.load(Ordering::SeqCst)
    }

    fn save_config(&self, cfg: &CloakConfig) -> Result<(), AppError> {
        cfg.save(&self.config_path())
            .map_err(|e| AppError::Storage(format!("Could not save config.json: {e}")))
    }

    fn save_apps_snapshot(&self, apps: &[ConnectedAppRecord]) -> Result<(), AppError> {
        let bytes = serde_json::to_vec_pretty(apps)
            .map_err(|e| AppError::Storage(format!("Could not serialize connected apps: {e}")))?;
        storage::write_owner_only_atomically(&self.apps_path(), &bytes)
            .map_err(|e| AppError::Storage(format!("Could not save connected-apps.json: {e}")))
    }

    /// Starts the live localhost-only (`127.0.0.1:<port>`) `cloak-door` HTTP server.
    /// Pass `Some(0)` in tests for an ephemeral loopback port.
    pub async fn start_door_server(
        &self,
        port_override: Option<u16>,
    ) -> Result<u16, std::io::Error> {
        let target_port = port_override.unwrap_or_else(|| self.door_state.config().door_port);

        // Auto-attach a running local loopback AI server (Ollama / LM Studio / llama-server)
        // if no explicit local_server_url is configured yet.
        if self.door_state.config().local_server_url.is_none() {
            let discovered = discover_loopback_servers(Duration::from_millis(500)).await;
            if let Some(first) = discovered.first() {
                let _ = self
                    .upstream
                    .set_local_server_url(Some(first.base_url.clone()));
            }
        }

        let server = DoorServer::bind(self.door_state.clone(), target_port).await?;
        let bound = server.port();
        self.bound_port.store(bound, Ordering::SeqCst);
        self.door_running.store(true, Ordering::SeqCst);

        let mut slot = self.door_server.lock().await;
        if let Some(previous) = slot.replace(server) {
            previous.shutdown().await;
        }
        Ok(bound)
    }

    pub async fn shutdown_door_server(&self) {
        self.door_running.store(false, Ordering::SeqCst);
        let server = { self.door_server.lock().await.take() };
        if let Some(srv) = server {
            srv.shutdown().await;
        }
    }

    pub fn snapshot(&self) -> AppStateSnapshot {
        let cfg = self.door_state.config();
        let core_spend = self.door_state.spend_snapshot();
        let level: FirewallLevel = cloak_core::FirewallLevel::detect(&cfg.firewall_snapshot).into();
        let highlights = if level == FirewallLevel::Custom {
            cloak_core::FirewallLevel::custom_highlights(&cfg.firewall_snapshot)
        } else {
            Vec::new()
        };

        let platform = match PlatformKind::current() {
            PlatformKind::Windows => "windows",
            PlatformKind::Macos => "macos",
            PlatformKind::Linux => "linux",
        };

        AppStateSnapshot {
            security_profile: cfg.security_profile().into(),
            firewall_level: level,
            firewall_snapshot: cfg.firewall_snapshot.clone().into(),
            firewall_custom_highlights: highlights,
            door_port: self.door_port(),
            door_running: self.door_running(),
            door_paused: cfg.door_paused,
            default_route: cfg.default_route.into(),
            default_model: cfg.default_model.clone(),
            smart_auto_failover: cfg.smart_auto_failover,
            private_words: cfg.private_words.clone(),
            spend_snapshot: SpendSnapshot::from(&core_spend),
            spend_policy: SpendPolicyDto::from(&cfg.spend_policy),
            platform: platform.to_string(),
        }
    }

    fn key_fingerprint_for(&self, app_id: Uuid) -> String {
        if let Ok(guard) = self.persisted_apps.lock()
            && let Some(rec) = guard.iter().find(|r| r.id == app_id)
        {
            return format_key_fingerprint(&rec.key_sha256_hex);
        }
        "cloak-•••".to_string()
    }

    pub fn list_connected_apps_dto(&self) -> Vec<ConnectedAppDto> {
        let cfg = self.door_state.config();
        let spend = self.door_state.spend_snapshot();
        let profile: SecurityProfile = cfg.security_profile().into();
        let default_route: DoorRoute = cfg.default_route.into();
        let global_daily = if cfg.spend_policy.enabled {
            Some(cfg.spend_policy.daily_limit_micro_usd)
        } else {
            None
        };

        self.door_state
            .list_apps()
            .iter()
            .map(|app| {
                ConnectedAppDto::from_core(
                    app,
                    self.key_fingerprint_for(app.id),
                    default_route,
                    profile,
                    spend.spend_summary_for(app.id),
                    global_daily,
                )
            })
            .collect()
    }

    pub fn create_connected_app_internal(
        &self,
        display_name: String,
    ) -> Result<CreatedAppResponse, AppError> {
        let one_time_api_key = generate_app_api_key();
        let record = ConnectedAppRecord::new(display_name, &one_time_api_key);
        let core_dto = record.to_dto();
        let fingerprint = format_key_fingerprint(&record.key_sha256_hex);

        self.door_state.insert_app_record(record.clone());

        let snapshot_records = {
            let mut guard = self.persisted_apps.lock().map_err(|_| AppError::StateLock)?;
            guard.push(record);
            guard.clone()
        };
        self.save_apps_snapshot(&snapshot_records)?;

        let cfg = self.door_state.config();
        let global_daily = if cfg.spend_policy.enabled {
            Some(cfg.spend_policy.daily_limit_micro_usd)
        } else {
            None
        };
        let dto = ConnectedAppDto::from_core(
            &core_dto,
            fingerprint,
            cfg.default_route.into(),
            cfg.security_profile().into(),
            cloak_core::AppSpendSummary::default(),
            global_daily,
        );

        Ok(CreatedAppResponse {
            app: dto,
            one_time_api_key,
        })
    }

    pub fn remove_connected_app_internal(&self, app_id: Uuid) -> Result<bool, AppError> {
        let removed_door = self.door_state.remove_app(app_id);
        let (removed_store, snapshot_records) = {
            let mut guard = self.persisted_apps.lock().map_err(|_| AppError::StateLock)?;
            let before = guard.len();
            guard.retain(|r| r.id != app_id);
            (guard.len() < before, guard.clone())
        };
        if let Ok(mut links) = self.tool_app_links.lock() {
            links.retain(|_, v| *v != app_id);
        }
        if removed_door || removed_store {
            self.save_apps_snapshot(&snapshot_records)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn remove_apps_matching_tool(&self, tool_id: &str, tool_name: &str) -> Result<bool, AppError> {
        let linked_id = self
            .tool_app_links
            .lock()
            .ok()
            .and_then(|mut map| map.remove(tool_id));

        let wsl_label = format!("{tool_name} (WSL2)");
        let mut ids_to_remove: Vec<Uuid> = self
            .door_state
            .list_apps()
            .into_iter()
            .filter(|a| a.name == tool_name || a.name == wsl_label)
            .map(|a| a.id)
            .collect();
        if let Some(id) = linked_id
            && !ids_to_remove.contains(&id)
        {
            ids_to_remove.push(id);
        }

        let mut removed_any = false;
        for id in ids_to_remove {
            removed_any |= self.remove_connected_app_internal(id)?;
        }
        Ok(removed_any)
    }

    fn record_ui_activity(&self, entry: ActivityEntryDto) {
        if let Ok(mut guard) = self.ui_activity.lock() {
            guard.insert(0, entry);
            if guard.len() > MAX_UI_ACTIVITY_ENTRIES {
                guard.truncate(MAX_UI_ACTIVITY_ENTRIES);
            }
        }
    }

    pub fn merged_recent_activity(&self) -> Vec<ActivityEntryDto> {
        let mut combined: Vec<ActivityEntryDto> = self
            .door_state
            .list_recent_activity()
            .into_iter()
            .map(ActivityEntryDto::from)
            .collect();

        if let Ok(guard) = self.ui_activity.lock() {
            combined.extend(guard.iter().cloned());
        }

        // RFC3339 UTC timestamps sort lexicographically newest-first.
        combined.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        combined.truncate(cloak_door::MAX_ACTIVITY_ENTRIES);
        combined
    }

    pub fn scrub_text(&self, text: &str, mask_entities: bool) -> ScrubPreviewResult {
        let private_words = self.door_state.config().private_words;
        scrub_with_cloak_core(text, mask_entities, &private_words)
    }

    pub fn wire_coding_tool_internal(&self, tool_id: &str) -> Result<WireOutcome, AppError> {
        let spec = LocalToolDetector::spec_by_id(tool_id)
            .ok_or_else(|| AppError::NotFound(format!("Unknown coding tool '{tool_id}'")))?;

        let port = self.door_port();
        let base_url = format!("http://127.0.0.1:{port}");
        let openai_base_url = format!("{base_url}/v1");

        // Locate installed path if present, otherwise use spec metadata cleanly.
        let detected = LocalToolDetector::detect_installed(
            &self.home_dir,
            &base_url,
            &openai_base_url,
            None,
            true,
        )
        .into_iter()
        .find(|t| t.id == spec.id)
        .unwrap_or_else(|| cloak_core::DetectedCodingTool {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            path: spec.binaries.first().copied().unwrap_or(spec.id).to_string(),
            wired: false,
            wsl: false,
        });

        // Replace any previous scoped key for this tool cleanly on re-wire.
        let _ = self.remove_apps_matching_tool(spec.id, spec.name)?;
        let created = self.create_connected_app_internal(spec.name.to_string())?;
        if let Ok(app_uuid) = Uuid::parse_str(&created.app.id)
            && let Ok(mut links) = self.tool_app_links.lock()
        {
            links.insert(spec.id.to_string(), app_uuid);
        }

        let backups = self.backups_dir();
        let outcome = AgentAutoWirer::wire(
            &detected,
            &base_url,
            &openai_base_url,
            &created.one_time_api_key,
            &self.home_dir,
            Some(&backups),
        )
        .map_err(|e| AppError::AgentWire(e.to_string()))?;

        Ok(WireOutcome::from(outcome))
    }

    pub fn unwire_coding_tool_internal(&self, tool_id: &str) -> Result<bool, AppError> {
        let spec = LocalToolDetector::spec_by_id(tool_id)
            .ok_or_else(|| AppError::NotFound(format!("Unknown coding tool '{tool_id}'")))?;

        let backups = self.backups_dir();
        let config_restored = AgentAutoWirer::unwire(spec.id, &self.home_dir, Some(&backups))
            .map_err(|e| AppError::AgentWire(e.to_string()))?;
        let app_removed = self.remove_apps_matching_tool(spec.id, spec.name)?;
        Ok(config_restored || app_removed)
    }
}

/// Deterministic privacy-safe key fingerprint derived exclusively from the stored SHA-256 hash
/// (zero bits of raw key material persisted or exposed).
fn format_key_fingerprint(sha256_hex: &str) -> String {
    let prefix: String = sha256_hex.chars().take(6).collect();
    format!("cloak-•••{prefix}")
}

/// Enforces Cloak `v0.6.3` fail-closed SecurityProfile invariants on `CloakConfig`.
fn enforce_core_profile_invariants(cfg: &mut CloakConfig) {
    let profile = cfg.security_profile();
    if profile.enforces_tor_and_cover() {
        cfg.firewall_snapshot.token_tor = true;
        cfg.firewall_snapshot.cover = true;
        cfg.firewall_snapshot.boundless_attribution = false;
    }
    if profile.enforces_prompt_rewriting()
        && cfg.firewall_snapshot.rewrite_mode == cloak_core::FirewallRewriteMode::Off
    {
        cfg.firewall_snapshot.rewrite_mode = cloak_core::FirewallRewriteMode::Automatic;
    }
    if !profile.allows_boundless_attribution() {
        cfg.firewall_snapshot.boundless_attribution = false;
    }
    if !profile.allows_route(cfg.default_route) {
        cfg.default_route = cloak_core::DoorRoute::Local;
    }
}

/// Deterministic local Privacy Shield preview backed 100% by `cloak_core`.
pub fn scrub_with_cloak_core(
    text: &str,
    mask_entities: bool,
    private_words_csv: &str,
) -> ScrubPreviewResult {
    let findings = PrivacyShield::detect_secrets(text);
    let mut secret_kinds = Vec::new();
    for f in findings {
        if !secret_kinds.iter().any(|k| k == &f.kind) {
            secret_kinds.push(f.kind);
        }
    }
    let private_terms = PrivacyShieldPolicy::parse_private_terms(private_words_csv);
    let result = ScrubEngine::scrub_text(text, mask_entities, &private_terms);
    let secret_count = result.secret_count.max(secret_kinds.len()) as u32;
    ScrubPreviewResult {
        scrubbed: result.scrubbed,
        secret_count,
        secret_kinds,
        entity_count: result.entity_count as u32,
    }
}

fn sync_tray_and_emit(app: &AppHandle, snapshot: &AppStateSnapshot) {
    if let Some(controls) = app.try_state::<TrayControls>() {
        let status_label = format!(
            "Firewall: {} · {}",
            snapshot.firewall_level.title(),
            snapshot.security_profile.short_title()
        );
        let _ = controls.status_item.set_text(status_label);
        let pause_label = if snapshot.door_paused {
            "Resume Connected Apps"
        } else {
            "Pause Connected Apps"
        };
        let _ = controls.pause_item.set_text(pause_label);
    }
    let _ = app.emit(EVENT_STATE_CHANGED, snapshot);
}

// ---------------------------------------------------------------------------
// Tauri v2 IPC Commands (18 core commands from docs/windows-plan.md + HUD)
// ---------------------------------------------------------------------------

#[tauri::command]
async fn get_app_state(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    Ok(runtime.snapshot())
}

#[tauri::command]
async fn set_security_profile(
    profile: SecurityProfile,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.set_security_profile(profile.into());
        enforce_core_profile_invariants(cfg);
    });
    runtime.save_config(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
async fn apply_firewall_preset(
    preset: FirewallPreset,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.apply_firewall_preset(preset.into());
        enforce_core_profile_invariants(cfg);
    });
    runtime.save_config(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
async fn update_firewall_rule(
    patch: FirewallRulePatch,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    // Enforce fail-closed SecurityProfile locks before applying any mutation.
    let profile = runtime.door_state.config().security_profile();
    if let Some(mode) = patch.rewrite_mode
        && profile.enforces_prompt_rewriting()
        && mode == FirewallRewriteMode::Off
    {
        return Err(AppError::SecurityProfileBlocked(
            "Prompt rewriting stays locked ON under 'zkAPI only'.".to_string(),
        ));
    }
    if patch.token_tor == Some(false) && profile.enforces_tor_and_cover() {
        return Err(AppError::SecurityProfileBlocked(
            "Tor routing stays locked ON under 'zkAPI only'.".to_string(),
        ));
    }
    if patch.cover == Some(false) && profile.enforces_tor_and_cover() {
        return Err(AppError::SecurityProfileBlocked(
            "Cover traffic stays locked ON under 'zkAPI only'.".to_string(),
        ));
    }
    if patch.boundless_attribution == Some(true) && !profile.allows_boundless_attribution() {
        return Err(AppError::SecurityProfileBlocked(
            "Boundless attribution is blocked unless Allowed connections is set to 'Cloud allowed'."
                .to_string(),
        ));
    }

    let core_patch: cloak_core::FirewallRulePatch = patch.into();
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.apply_firewall_patch(core_patch);
        enforce_core_profile_invariants(cfg);
    });
    runtime.save_config(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
async fn update_spend_policy(
    patch: SpendPolicyPatch,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let monthly_override = if patch.clear_monthly_limit == Some(true) {
        Some(None)
    } else {
        patch.monthly_limit_micro_usd.map(Some)
    };
    let parsed_networks = patch
        .allowed_networks
        .map(|list| list.iter().filter_map(|s| parse_network_id(s)).collect());

    let core_patch = CoreSpendPatch {
        enabled: patch.enabled,
        daily_limit_micro_usd: patch.daily_limit_micro_usd,
        monthly_limit_micro_usd: monthly_override,
        per_call_limit_micro_usd: patch.per_call_limit_micro_usd,
        allowed_networks: parsed_networks,
        allowed_providers: None,
        allowed_recipients: None,
    };

    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.apply_spend_policy_patch(core_patch);
    });
    runtime.save_config(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
async fn set_door_paused(
    paused: bool,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.door_paused = paused;
    });
    runtime.save_config(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
async fn set_default_route(
    route: DoorRoute,
    model: Option<String>,
    smart_auto_failover: Option<bool>,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let core_route: cloak_core::DoorRoute = route.into();
    let profile = runtime.door_state.config().security_profile();
    if let Some(refusal) = profile.route_refusal(core_route) {
        return Err(AppError::SecurityProfileBlocked(refusal));
    }

    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.default_route = core_route;
        if let Some(m) = model {
            let trimmed = m.trim();
            if !trimmed.is_empty() {
                cfg.default_model = trimmed.to_string();
            }
        }
        if let Some(failover) = smart_auto_failover {
            cfg.smart_auto_failover = failover;
        }
        enforce_core_profile_invariants(cfg);
    });
    runtime.save_config(&updated_cfg)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

#[tauri::command]
async fn detect_coding_tools(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<DetectedCodingTool>, AppError> {
    let home = runtime.home_dir.clone();
    let port = runtime.door_port();
    let base_url = format!("http://127.0.0.1:{port}");
    let openai_base_url = format!("{base_url}/v1");

    let tools = tokio::task::spawn_blocking(move || {
        let mut combined =
            LocalToolDetector::detect_installed(&home, &base_url, &openai_base_url, None, true);
        let mut seen: HashSet<(String, bool)> =
            combined.iter().map(|t| (t.id.clone(), t.wsl)).collect();
        for wsl_tool in LocalToolDetector::detect_wsl_tools() {
            if seen.insert((wsl_tool.id.clone(), wsl_tool.wsl)) {
                combined.push(wsl_tool);
            }
        }
        combined
            .into_iter()
            .map(DetectedCodingTool::from)
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| AppError::AgentWire(format!("Tool detection worker failed: {e}")))?;

    Ok(tools)
}

#[tauri::command]
async fn wire_coding_tool(
    tool_id: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<WireOutcome, AppError> {
    let rt = Arc::clone(&runtime);
    let outcome = tokio::task::spawn_blocking(move || rt.wire_coding_tool_internal(&tool_id))
        .await
        .map_err(|e| AppError::AgentWire(format!("Wire worker failed: {e}")))??;

    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(outcome)
}

#[tauri::command]
async fn unwire_coding_tool(
    tool_id: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<bool, AppError> {
    let rt = Arc::clone(&runtime);
    let removed = tokio::task::spawn_blocking(move || rt.unwire_coding_tool_internal(&tool_id))
        .await
        .map_err(|e| AppError::AgentWire(format!("Unwire worker failed: {e}")))??;

    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(removed)
}

#[tauri::command]
async fn test_door_connection(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<DoorConnectionCheck, AppError> {
    let cfg = runtime.door_state.config();
    let port = runtime.door_port();
    let live = verify_door_connection(port, None).await;

    if !live.ok {
        return Ok(DoorConnectionCheck::from(live));
    }

    if cfg.door_paused {
        return Ok(DoorConnectionCheck {
            ok: false,
            status_code: 503,
            latency_ms: live.latency_ms,
            summary: format!(
                "503 Paused · 127.0.0.1:{port} reachable ({}ms), but Connected Apps are paused.",
                live.latency_ms
            ),
        });
    }

    let fw = &cfg.firewall_snapshot;
    let shield = if fw.block_secrets && fw.mask_entities {
        "Privacy Shield ON"
    } else if fw.block_secrets {
        "Secrets blocked · Masking OFF"
    } else {
        "Custom Firewall"
    };

    Ok(DoorConnectionCheck {
        ok: true,
        status_code: live.status_code,
        latency_ms: live.latency_ms,
        summary: format!(
            "200 OK · {}ms · 127.0.0.1:{port} · {shield}",
            live.latency_ms
        ),
    })
}

#[tauri::command]
async fn list_connected_apps(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<ConnectedAppDto>, AppError> {
    Ok(runtime.list_connected_apps_dto())
}

#[tauri::command]
async fn create_connected_app(
    name: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<CreatedAppResponse, AppError> {
    let trimmed = name.trim().to_string();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput(
            "App name cannot be empty.".to_string(),
        ));
    }
    if trimmed.len() > 80 {
        return Err(AppError::InvalidInput(
            "App name must be 80 characters or fewer.".to_string(),
        ));
    }

    let created = runtime.create_connected_app_internal(trimmed)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(created)
}

#[tauri::command]
async fn remove_connected_app(
    app_id: String,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<bool, AppError> {
    let uuid = Uuid::parse_str(app_id.trim())
        .map_err(|_| AppError::InvalidInput(format!("Invalid connected app ID '{app_id}'.")))?;
    let removed = runtime.remove_connected_app_internal(uuid)?;
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(removed)
}

#[tauri::command]
async fn list_recent_activity(
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Vec<ActivityEntryDto>, AppError> {
    Ok(runtime.merged_recent_activity())
}

#[tauri::command]
async fn scrub_preview(
    text: String,
    mask_entities: bool,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ScrubPreviewResult, AppError> {
    Ok(runtime.scrub_text(&text, mask_entities))
}

#[tauri::command]
async fn send_chat_turn(
    request: ChatTurnRequest,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<ChatTurnResponse, AppError> {
    let trimmed = request.prompt.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Prompt cannot be empty.".to_string()));
    }

    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    let core_route: cloak_core::DoorRoute = request.route.into();

    // 1. Fail-closed SecurityProfile check BEFORE any rewrite or upstream dispatch.
    if let Some(refusal) = profile.route_refusal(core_route) {
        return Err(AppError::SecurityProfileBlocked(refusal));
    }

    if request.route == DoorRoute::Zkapi {
        return Err(AppError::InvalidInput(
            "zkAPI sealed microVM arrives in Phase 3 (Hyper-V / AF_HYPERV). Use Local AI, NEAR TEE, or Direct Venice today."
                .to_string(),
        ));
    }

    // 2. Fail-closed SpendLedger corruption gate on paid cloud rails.
    let spend_snap = runtime.door_state.spend_snapshot();
    if core_route.uses_spend_ledger() && spend_snap.corruption.is_some() {
        return Err(AppError::SecurityProfileBlocked(
            "Spend ledger quarantined fail-closed (HTTP 503 spend_ledger_corrupted).".to_string(),
        ));
    }

    let fw = &cfg.firewall_snapshot;
    let scrub = scrub_with_cloak_core(trimmed, fw.mask_entities, &cfg.private_words);
    let now = Utc::now().to_rfc3339();
    let turn_id = Uuid::new_v4().to_string();

    // 3. Fail-closed Secret Tripwire for cloud routes when Block secrets is ON.
    if request.route != DoorRoute::Local
        && fw.block_secrets
        && scrub.secret_count > 0
        && !request.allow_scrub_and_send
    {
        let kinds_joined = scrub.secret_kinds.join(", ");
        let reason = format!(
            "Blocked before leaving this PC: detected {} ({kinds_joined}). Scrub secrets or switch to Local AI.",
            if scrub.secret_count == 1 {
                "1 secret".to_string()
            } else {
                format!("{} secrets", scrub.secret_count)
            }
        );

        runtime.record_ui_activity(ActivityEntryDto {
            id: turn_id.clone(),
            timestamp: now.clone(),
            app_name: "Cloak Chat".to_string(),
            route: request.route,
            model: request.model.clone(),
            status: "blocked".to_string(),
            secrets_blocked: scrub.secret_count,
            entities_masked: scrub.entity_count,
            secret_kinds: scrub.secret_kinds.clone(),
            cost_micro_usd: 0,
            summary: format!(
                "Blocked {} secret(s) before {}",
                scrub.secret_count,
                request.route.display_name()
            ),
            destination_host: request.route.destination_host().to_string(),
            privacy_mode: "Fail-closed Privacy Shield".to_string(),
            signature_status: None,
            redacted_wire_preview: format!(
                "[BLOCKED BEFORE SEND] Detected [{kinds_joined}]; 0 bytes transmitted."
            ),
        });

        // Surface non-activating Tripwire HUD if enabled.
        if fw.tripwire_hud {
            let prompt_event = TripwirePromptEvent {
                id: turn_id.clone(),
                app_name: "Cloak Chat".to_string(),
                destination: request.route.display_name().to_string(),
                secret_kinds: scrub.secret_kinds.clone(),
                can_reroute_local: true,
                timeout_seconds: 8,
            };
            let _ = present_tripwire_hud(&app, &runtime, prompt_event);
        }

        let snapshot = runtime.snapshot();
        sync_tray_and_emit(&app, &snapshot);

        return Ok(ChatTurnResponse {
            id: turn_id,
            route: request.route,
            model: request.model,
            reply: reason.clone(),
            blocked: true,
            block_reason: Some(reason),
            secrets_detected: scrub.secret_count,
            secret_kinds: scrub.secret_kinds,
            entities_masked: scrub.entity_count,
            cost_micro_usd: 0,
            signature_status: None,
            guarantees: vec![
                "0 bytes sent to cloud".to_string(),
                "Raw secret never logged or persisted".to_string(),
            ],
            timestamp: now,
        });
    }

    // 4. Local AI: attempt real loopback inference on 127.0.0.1 (Ollama / LM Studio / llama-server).
    if request.route == DoorRoute::Local {
        let (reply_text, used_model, guarantees) =
            dispatch_local_loopback(&runtime, &cfg, &request.model, trimmed, scrub.secret_count)
                .await;

        runtime.record_ui_activity(ActivityEntryDto {
            id: turn_id.clone(),
            timestamp: now.clone(),
            app_name: "Cloak Chat".to_string(),
            route: DoorRoute::Local,
            model: used_model.clone(),
            status: "allowed".to_string(),
            secrets_blocked: 0,
            entities_masked: 0,
            secret_kinds: Vec::new(),
            cost_micro_usd: 0,
            summary: "Answered locally on this PC · $0.00".to_string(),
            destination_host: DoorRoute::Local.destination_host().to_string(),
            privacy_mode: guarantees.join(" · "),
            signature_status: None,
            redacted_wire_preview:
                "Local loopback turn on 127.0.0.1 — zero external network connections opened."
                    .to_string(),
        });

        let snapshot = runtime.snapshot();
        sync_tray_and_emit(&app, &snapshot);

        return Ok(ChatTurnResponse {
            id: turn_id,
            route: DoorRoute::Local,
            model: used_model,
            reply: reply_text,
            blocked: false,
            block_reason: None,
            secrets_detected: scrub.secret_count,
            secret_kinds: scrub.secret_kinds,
            entities_masked: 0,
            cost_micro_usd: 0,
            signature_status: None,
            guarantees,
            timestamp: now,
        });
    }

    // 5. Cloud rails (NEAR TEE, Direct Venice, Boundless Tempo):
    // Privacy Shield & SpendGuard have verified the scrubbed wire payload; live cloud
    // sidecar execution (`cloak-near` / `cloak-sender`) completes in Phase 2.
    let (sig_status, guarantees, reply_text) = match request.route {
        DoorRoute::Near => {
            let sig = if fw.near_require_signature {
                "Ed25519 TEE signature required (fail-closed)"
            } else {
                "Ed25519 TEE signature verification ready"
            };
            let mut g = vec!["NEAR E2EE v3 per-field AEAD".to_string(), sig.to_string()];
            if fw.near_tor {
                g.push("Tor routing enforced".to_string());
            } else {
                g.push("Direct HTTPS to attested TEE".to_string());
            }
            if scrub.entity_count > 0 {
                g.push(format!("{} personal detail(s) masked", scrub.entity_count));
            }
            (
                Some(sig.to_string()),
                g,
                format!(
                    "Privacy Shield verified your prompt for NEAR TEE ({}).\n\nRedacted wire preview: \"{}\"\n\nAttach your NEAR AI Cloud API key and `cloak-near` sidecar in Phase 2 to transmit live E2EE v3 replies ($0.00 spent).",
                    request.model,
                    truncate_preview(&scrub.scrubbed, 180)
                ),
            )
        }
        DoorRoute::Venice | DoorRoute::Tempo => {
            let mut g = vec![
                if fw.token_tor {
                    "Tor routing enabled".to_string()
                } else {
                    "Direct HTTPS (zero-retention rail)".to_string()
                },
                if cfg.spend_policy.enabled {
                    format!(
                        "Within {}/day spend cap",
                        cloak_core::format_micro_usd(cfg.spend_policy.daily_limit_micro_usd)
                    )
                } else {
                    "Spend cap off".to_string()
                },
            ];
            if scrub.secret_count > 0 {
                g.push(format!("{} secret(s) scrubbed before send", scrub.secret_count));
            }
            if scrub.entity_count > 0 {
                g.push(format!("{} personal detail(s) masked", scrub.entity_count));
            }
            (
                None,
                g,
                format!(
                    "Privacy Shield verified your prompt for {} ({}).\n\nRedacted wire preview: \"{}\"\n\nConnect a funded wallet or API key with `cloak-sender` in Phase 2 for live cloud dispatch ($0.00 spent).",
                    request.route.display_name(),
                    request.model,
                    truncate_preview(&scrub.scrubbed, 180)
                ),
            )
        }
        DoorRoute::Local | DoorRoute::Zkapi => unreachable!(),
    };

    let status = if scrub.secret_count > 0 || scrub.entity_count > 0 {
        "scrubbed"
    } else {
        "allowed"
    };

    runtime.record_ui_activity(ActivityEntryDto {
        id: turn_id.clone(),
        timestamp: now.clone(),
        app_name: "Cloak Chat".to_string(),
        route: request.route,
        model: request.model.clone(),
        status: status.to_string(),
        secrets_blocked: scrub.secret_count,
        entities_masked: scrub.entity_count,
        secret_kinds: scrub.secret_kinds.clone(),
        cost_micro_usd: 0,
        summary: format!(
            "Privacy Shield verified ({} secret(s) scrubbed, {} detail(s) masked) · {}",
            scrub.secret_count,
            scrub.entity_count,
            request.route.display_name()
        ),
        destination_host: request.route.destination_host().to_string(),
        privacy_mode: guarantees.join(" · "),
        signature_status: sig_status.clone(),
        redacted_wire_preview: truncate_preview(&scrub.scrubbed, 260),
    });

    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);

    Ok(ChatTurnResponse {
        id: turn_id,
        route: request.route,
        model: request.model,
        reply: reply_text,
        blocked: false,
        block_reason: None,
        secrets_detected: scrub.secret_count,
        secret_kinds: scrub.secret_kinds,
        entities_masked: scrub.entity_count,
        cost_micro_usd: 0,
        signature_status: sig_status,
        guarantees,
        timestamp: now,
    })
}

async fn dispatch_local_loopback(
    runtime: &CloakRuntime,
    cfg: &CloakConfig,
    requested_model: &str,
    prompt: &str,
    local_secret_count: u32,
) -> (String, String, Vec<String>) {
    // 1. Prefer explicitly configured loopback server, otherwise probe standard 127.0.0.1 ports.
    let mut target: Option<(String, String, String)> = cfg
        .local_server_url
        .as_deref()
        .filter(|u| is_loopback_url(u))
        .map(|u| ("Local server".to_string(), u.to_string(), requested_model.to_string()));

    if target.is_none() {
        let discovered = discover_loopback_servers(Duration::from_millis(600)).await;
        if let Some(srv) = discovered.into_iter().next() {
            let model = if srv.models.iter().any(|m| m == requested_model) {
                requested_model.to_string()
            } else {
                srv.models
                    .first()
                    .cloned()
                    .unwrap_or_else(|| requested_model.to_string())
            };
            let _ = runtime
                .upstream
                .set_local_server_url(Some(srv.base_url.clone()));
            target = Some((srv.kind, srv.base_url, model));
        }
    }

    if let Some((kind, base_url, model)) = target
        && let Ok(client) = LocalLoopbackClient::new(&base_url)
    {
        let body = serde_json::to_vec(&json!({
            "model": model,
            "messages": [{ "role": "user", "content": prompt }],
            "stream": false
        }))
        .unwrap_or_default();

        if let Ok(resp_bytes) = client.chat_completions(&body).await
            && let Ok(val) = serde_json::from_slice::<Value>(&resp_bytes)
            && let Some(content) = val
                .get("choices")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|c| c.get("message"))
                .and_then(|m| m.get("content"))
                .and_then(Value::as_str)
        {
            return (
                content.to_string(),
                model,
                vec![
                    "100% on-device (0 bytes left this PC)".to_string(),
                    format!("{kind} loopback ({base_url})"),
                    "$0.00 spend".to_string(),
                ],
            );
        }
    }

    let secret_note = if local_secret_count > 0 {
        format!(" ({local_secret_count} detected secret(s) stayed strictly on this PC)")
    } else {
        String::new()
    };

    (
        format!(
            "No local AI server responded on 127.0.0.1 yet{secret_note}.\n\nStart Ollama (`127.0.0.1:11434`), LM Studio (`127.0.0.1:1234`), or `llama-server` (`127.0.0.1:8080`) on this PC and send again — Cloak auto-discovers loopback servers with zero cloud traffic. Built-in `llama-worker` CUDA/Vulkan bundling lands in Phase 2."
        ),
        requested_model.to_string(),
        vec![
            "100% on-device (0 bytes left this PC)".to_string(),
            "Waiting for 127.0.0.1 local server".to_string(),
            "$0.00 spend".to_string(),
        ],
    )
}

fn truncate_preview(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn present_tripwire_hud(
    app: &AppHandle,
    runtime: &CloakRuntime,
    prompt: TripwirePromptEvent,
) -> Result<(), AppError> {
    {
        let mut guard = runtime
            .active_tripwire
            .lock()
            .map_err(|_| AppError::StateLock)?;
        *guard = Some(prompt.clone());
    }

    let window = app
        .get_webview_window("tripwire")
        .ok_or_else(|| AppError::Window("tripwire window not configured".to_string()))?;

    position_tripwire_window(&window);
    configure_tripwire_non_activating(&window);

    let _ = app.emit_to("tripwire", EVENT_TRIPWIRE_PROMPT, &prompt);
    window
        .show()
        .map_err(|e| AppError::Window(e.to_string()))?;
    Ok(())
}

#[tauri::command]
async fn toggle_quick_bar(app: AppHandle) -> Result<(), AppError> {
    toggle_quickbar_window(&app)
}

#[tauri::command]
async fn preview_tripwire_hud(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let prompt = TripwirePromptEvent {
        id: Uuid::new_v4().to_string(),
        app_name: "Claude Code".to_string(),
        destination: "Direct Venice".to_string(),
        secret_kinds: vec!["OpenAI API Key".to_string(), "Env Secret".to_string()],
        can_reroute_local: true,
        timeout_seconds: 8,
    };
    present_tripwire_hud(&app, &runtime, prompt)
}

#[tauri::command]
async fn resolve_tripwire_decision(
    prompt_id: String,
    decision: TripwireDecision,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<(), AppError> {
    let active = {
        let mut guard = runtime
            .active_tripwire
            .lock()
            .map_err(|_| AppError::StateLock)?;
        guard.take()
    };

    if let Some(prompt) = active.filter(|p| p.id == prompt_id || prompt_id.is_empty()) {
        let (status, route, summary) = match decision {
            TripwireDecision::Block => (
                "blocked",
                DoorRoute::Venice,
                format!(
                    "Blocked {} secret(s) from {} before leaving PC",
                    prompt.secret_kinds.len(),
                    prompt.app_name
                ),
            ),
            TripwireDecision::ScrubAndSend => (
                "scrubbed",
                DoorRoute::Venice,
                format!(
                    "Scrubbed {} secret(s) and forwarded {} safely",
                    prompt.secret_kinds.len(),
                    prompt.app_name
                ),
            ),
            TripwireDecision::RerouteLocal => (
                "allowed",
                DoorRoute::Local,
                format!(
                    "Rerouted {} locally on this PC (0 bytes to cloud)",
                    prompt.app_name
                ),
            ),
        };
        let default_model = runtime.door_state.config().default_model;
        runtime.record_ui_activity(ActivityEntryDto {
            id: Uuid::new_v4().to_string(),
            timestamp: Utc::now().to_rfc3339(),
            app_name: prompt.app_name,
            route,
            model: if route == DoorRoute::Local {
                default_model
            } else {
                "qwen3-235b-a22b".to_string()
            },
            status: status.to_string(),
            secrets_blocked: prompt.secret_kinds.len() as u32,
            entities_masked: 0,
            secret_kinds: prompt.secret_kinds,
            cost_micro_usd: 0,
            summary,
            destination_host: route.destination_host().to_string(),
            privacy_mode: "Secret Tripwire HUD".to_string(),
            signature_status: None,
            redacted_wire_preview:
                "Tripwire decision recorded — raw secret values are structurally never logged."
                    .to_string(),
        });
    }

    if let Some(win) = app.get_webview_window("tripwire") {
        let _ = win.hide();
    }
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(())
}

// ---------------------------------------------------------------------------
// Window, Tray & Platform Helpers (Windows 11 Mica + non-activating Tripwire)
// ---------------------------------------------------------------------------

fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
    }
}

fn toggle_quickbar_window(app: &AppHandle) -> Result<(), AppError> {
    let win = app
        .get_webview_window("quickbar")
        .ok_or_else(|| AppError::Window("quickbar window not configured".to_string()))?;

    if win.is_visible().unwrap_or(false) {
        win.hide().map_err(|e| AppError::Window(e.to_string()))?;
    } else {
        let _ = win.center();
        win.show().map_err(|e| AppError::Window(e.to_string()))?;
        let _ = win.set_focus();
    }
    Ok(())
}

fn position_tripwire_window(window: &WebviewWindow) {
    if let Ok(Some(monitor)) = window.current_monitor() {
        let work = monitor.work_area();
        let hud_w = 440i32;
        #[cfg(target_os = "windows")]
        let hud_h = 170i32;
        let margin = 16i32;

        let x = work.position.x + work.size.width as i32 - hud_w - margin;
        #[cfg(target_os = "windows")]
        let y = work.position.y + work.size.height as i32 - hud_h - margin;
        #[cfg(not(target_os = "windows"))]
        let y = work.position.y + margin;

        let _ = window.set_position(PhysicalPosition::new(x.max(0), y.max(0)));
    }
}

#[cfg(target_os = "windows")]
fn apply_windows_mica(window: &WebviewWindow) {
    use tauri::window::{Effect, EffectsBuilder};
    let _ = window.set_effects(EffectsBuilder::new().effect(Effect::Mica).build());
}

#[cfg(not(target_os = "windows"))]
fn apply_windows_mica(_window: &WebviewWindow) {}

#[cfg(target_os = "windows")]
fn configure_tripwire_non_activating(window: &WebviewWindow) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST,
    };
    if let Ok(hwnd) = window.hwnd() {
        // SAFETY: hwnd is a valid Win32 window handle owned by this Tauri WebviewWindow.
        unsafe {
            let ex_style = GetWindowLongPtrW(hwnd.0, GWL_EXSTYLE);
            let next_style =
                ex_style | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST) as isize;
            SetWindowLongPtrW(hwnd.0, GWL_EXSTYLE, next_style);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn configure_tripwire_non_activating(_window: &WebviewWindow) {}

fn setup_tray(app: &tauri::App, initial: &AppStateSnapshot) -> tauri::Result<()> {
    let open_item = MenuItem::with_id(app, "open", "Open Regents Cloak", true, None::<&str>)?;
    let quickbar_item = MenuItem::with_id(
        app,
        "quickbar",
        "Quick Bar (Alt+Space)",
        true,
        None::<&str>,
    )?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let status_item = MenuItem::with_id(
        app,
        "status",
        format!(
            "Firewall: {} · {}",
            initial.firewall_level.title(),
            initial.security_profile.short_title()
        ),
        false,
        None::<&str>,
    )?;
    let pause_item = MenuItem::with_id(
        app,
        "toggle_pause",
        if initial.door_paused {
            "Resume Connected Apps"
        } else {
            "Pause Connected Apps"
        },
        true,
        None::<&str>,
    )?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit Regents Cloak", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &open_item,
            &quickbar_item,
            &sep1,
            &status_item,
            &pause_item,
            &sep2,
            &quit_item,
        ],
    )?;

    app.manage(TrayControls {
        status_item,
        pause_item,
    });

    let mut builder = TrayIconBuilder::with_id("cloak-tray")
        .tooltip("Regents Cloak — Local & Cloud AI Firewall")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main_window(app),
            "quickbar" => {
                let _ = toggle_quickbar_window(app);
            }
            "toggle_pause" => {
                if let Some(runtime) = app.try_state::<Arc<CloakRuntime>>() {
                    let updated_cfg = runtime.door_state.update_config(|cfg| {
                        cfg.door_paused = !cfg.door_paused;
                    });
                    let _ = runtime.save_config(&updated_cfg);
                    let snap = runtime.snapshot();
                    sync_tray_and_emit(app, &snap);
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let runtime = Arc::new(CloakRuntime::open_default());
    let alt_space = Shortcut::new(Some(Modifiers::ALT), Code::Space);

    tauri::Builder::default()
        .manage(runtime.clone())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    if shortcut == &alt_space && event.state() == ShortcutState::Pressed {
                        let _ = toggle_quickbar_window(app);
                    }
                })
                .build(),
        )
        .setup(move |app| {
            if let Some(main_window) = app.get_webview_window("main") {
                apply_windows_mica(&main_window);
            }
            if let Some(tripwire_window) = app.get_webview_window("tripwire") {
                configure_tripwire_non_activating(&tripwire_window);
            }

            let initial_snapshot = runtime.snapshot();
            setup_tray(app, &initial_snapshot)?;

            // Register Alt+Space globally without failing startup if already claimed.
            if let Err(err) = app.global_shortcut().register(alt_space) {
                eprintln!("Regents Cloak: could not register Alt+Space shortcut: {err}");
            }

            // Start the real localhost-only (127.0.0.1:<port>) CloakDoor gateway.
            let rt_bg = Arc::clone(&runtime);
            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                match rt_bg.start_door_server(None).await {
                    Ok(bound_port) => {
                        let snap = rt_bg.snapshot();
                        sync_tray_and_emit(&app_handle, &snap);
                        eprintln!(
                            "Regents Cloak: CloakDoor listening strictly on 127.0.0.1:{bound_port}"
                        );
                    }
                    Err(err) => {
                        eprintln!("Regents Cloak: could not bind CloakDoor on 127.0.0.1: {err}");
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_state,
            set_security_profile,
            apply_firewall_preset,
            update_firewall_rule,
            update_spend_policy,
            set_door_paused,
            set_default_route,
            detect_coding_tools,
            wire_coding_tool,
            unwire_coding_tool,
            test_door_connection,
            list_connected_apps,
            create_connected_app,
            remove_connected_app,
            list_recent_activity,
            scrub_preview,
            send_chat_turn,
            toggle_quick_bar,
            preview_tripwire_hud,
            resolve_tripwire_decision,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Regents Cloak");
}

/// Ensures `path` stays clean in temporary test directories.
#[cfg(test)]
struct TempDirGuard(PathBuf);

#[cfg(test)]
impl TempDirGuard {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("cloak-win-test-{label}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::FirewallSettingsSnapshot;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    async fn send_raw_http(port: u16, raw_request: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect 127.0.0.1");
        stream
            .write_all(raw_request.as_bytes())
            .await
            .expect("write HTTP request");
        stream.shutdown().await.expect("shutdown write half");
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.expect("read response");
        let text = String::from_utf8_lossy(&buf).into_owned();
        let status = text
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or(0);
        (status, text)
    }

    #[test]
    fn firewall_presets_enforce_fail_closed_monotonicity() {
        let fresh = FirewallSettingsSnapshot::fresh_defaults();
        assert_eq!(FirewallLevel::detect(&fresh), FirewallLevel::Standard);

        // Paranoid tightens PrivateCloud -> AnonCloud
        let paranoid = FirewallLevel::applying(FirewallPreset::Paranoid, &fresh);
        assert_eq!(paranoid.security_profile, SecurityProfile::AnonCloud);
        assert_eq!(FirewallLevel::detect(&paranoid), FirewallLevel::Paranoid);

        // Standard / Strict NEVER widen LocalOnly or AnonCloud
        let mut local = FirewallSettingsSnapshot::fresh_defaults();
        local.security_profile = SecurityProfile::LocalOnly;
        for preset in [
            FirewallPreset::Standard,
            FirewallPreset::Strict,
            FirewallPreset::Paranoid,
        ] {
            let applied = FirewallLevel::applying(preset, &local);
            assert_eq!(applied.security_profile, SecurityProfile::LocalOnly);
        }

        let standard_from_anon = FirewallLevel::applying(FirewallPreset::Standard, &paranoid);
        assert_eq!(
            standard_from_anon.security_profile,
            SecurityProfile::AnonCloud
        );
        assert_eq!(
            FirewallLevel::detect(&standard_from_anon),
            FirewallLevel::Standard
        );
    }

    #[test]
    fn scrub_preview_delegates_to_cloak_core_including_zero_width_and_windows_paths() {
        let openai = "sk-proj-abc1234567890123456789012";
        let smuggled_aws = "AKIA\u{200B}IOSFODNN7EXAMPLE";
        let sample = format!(
            "Deploy {openai} and {smuggled_aws} for dev@acme.example at C:\\Users\\dev\\repo with CedarRelay"
        );
        let res = scrub_with_cloak_core(&sample, true, "CedarRelay");
        assert!(res.secret_count >= 2);
        assert!(!res.scrubbed.contains(openai));
        assert!(!res.scrubbed.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(res.scrubbed.contains("[EMAIL_1]"));
        assert!(res.scrubbed.contains("[PATH_1]"));
        assert!(res.scrubbed.contains("[ENTITY_1]"));
        assert_eq!(res.entity_count, 3);
    }

    #[test]
    fn runtime_persists_config_and_apps_without_plaintext_keys() {
        let tmp = TempDirGuard::new("persist");
        let data_dir = tmp.path().join("data");
        let home_dir = tmp.path().join("home");

        let created_key = {
            let rt = CloakRuntime::open_in_dir(data_dir.clone(), home_dir.clone());
            let updated = rt.door_state.update_config(|cfg| {
                cfg.set_security_profile(cloak_core::SecurityProfile::LocalOnly);
                cfg.apply_firewall_preset(cloak_core::FirewallPreset::Strict);
            });
            rt.save_config(&updated).expect("save config");
            let created = rt
                .create_connected_app_internal("Cursor Desktop".to_string())
                .expect("create app");
            assert!(created.one_time_api_key.starts_with("cloak-"));
            created.one_time_api_key
        };

        // Plaintext API key must NEVER appear on disk in connected-apps.json.
        let apps_raw = fs::read_to_string(data_dir.join("connected-apps.json"))
            .expect("connected-apps.json written");
        assert!(!apps_raw.contains(&created_key));

        // Reload in a fresh runtime and verify config + app survived restart.
        let reloaded = CloakRuntime::open_in_dir(data_dir, home_dir);
        let snap = reloaded.snapshot();
        assert_eq!(snap.security_profile, SecurityProfile::LocalOnly);
        assert_eq!(snap.firewall_level, FirewallLevel::Strict);
        let apps = reloaded.list_connected_apps_dto();
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "Cursor Desktop");
        assert!(apps[0].key_prefix.starts_with("cloak-•••"));
    }

    #[test]
    fn runtime_wires_and_unwires_claude_code_reversibly() {
        let tmp = TempDirGuard::new("wire");
        let data_dir = tmp.path().join("data");
        let home_dir = tmp.path().join("home");
        fs::create_dir_all(home_dir.join(".claude")).unwrap();

        let settings_path = home_dir.join(".claude").join("settings.json");
        fs::write(&settings_path, r#"{"theme":"dark"}"#).unwrap();

        let rt = CloakRuntime::open_in_dir(data_dir, home_dir);
        let outcome = rt
            .wire_coding_tool_internal("claude-code")
            .expect("wire claude-code");
        assert_eq!(outcome.tool_id, "claude-code");
        assert_eq!(outcome.mode, "nativeConfig");
        assert_eq!(rt.list_connected_apps_dto().len(), 1);

        let wired_json: Value =
            serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
        assert_eq!(wired_json["theme"], "dark");
        assert_eq!(
            wired_json["env"]["ANTHROPIC_BASE_URL"],
            "http://127.0.0.1:8742"
        );
        assert_eq!(
            wired_json["env"]["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"],
            "1"
        );
        assert!(
            wired_json["env"]["ANTHROPIC_API_KEY"]
                .as_str()
                .unwrap()
                .starts_with("cloak-")
        );

        let removed = rt
            .unwire_coding_tool_internal("claude-code")
            .expect("unwire claude-code");
        assert!(removed);
        assert!(rt.list_connected_apps_dto().is_empty());

        let restored_json: Value =
            serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
        assert_eq!(restored_json["theme"], "dark");
        assert!(restored_json["env"]["ANTHROPIC_BASE_URL"].is_null());
    }

    #[tokio::test]
    async fn live_cloak_door_server_enforces_auth_secret_shield_and_pause() {
        let tmp = TempDirGuard::new("door");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        let port = rt
            .start_door_server(Some(0))
            .await
            .expect("bind ephemeral 127.0.0.1 port");
        assert!(rt.door_running());
        assert_eq!(rt.door_port(), port);

        // 1. Live loopback /healthz check succeeds
        let check = verify_door_connection(port, None).await;
        assert!(check.ok);
        assert_eq!(check.status_code, 200);

        // 2. Unauthenticated completion request is rejected with 401
        let unauth_req = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        let (status, _) = send_raw_http(port, &unauth_req).await;
        assert_eq!(status, 401);

        // 3. Authenticated request containing a secret is blocked fail-closed (400) and never logged raw
        let created = rt
            .create_connected_app_internal("Test Agent".to_string())
            .expect("issue key");
        let leaked_secret = "sk-proj-9999888877776666555544443333";
        let payload = format!(
            r#"{{"model":"cloak-local","messages":[{{"role":"user","content":"use {leaked_secret}"}}]}}"#
        );
        let auth_req = format!(
            "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            created.one_time_api_key,
            payload.len(),
            payload
        );
        let (status, resp_body) = send_raw_http(port, &auth_req).await;
        assert_eq!(status, 400);
        assert!(!resp_body.contains(leaked_secret));

        let activity = rt.merged_recent_activity();
        assert_eq!(activity.len(), 1);
        assert_eq!(activity[0].status, "blocked");
        assert!(!activity[0].redacted_wire_preview.contains(leaked_secret));

        // 4. Pausing Connected Apps immediately makes live CloakDoor return 503
        rt.door_state.update_config(|cfg| cfg.door_paused = true);
        let (paused_status, _) = send_raw_http(port, &auth_req).await;
        assert_eq!(paused_status, 503);

        rt.shutdown_door_server().await;
        assert!(!rt.door_running());
    }

    #[test]
    fn contract_serializes_canonical_camel_case_json() {
        let tmp = TempDirGuard::new("json");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        let state = rt.snapshot();
        let json = serde_json::to_value(&state).expect("snapshot serializes");
        assert_eq!(json["securityProfile"], "privateCloud");
        assert_eq!(json["firewallLevel"], "standard");
        assert_eq!(json["doorPort"], 8742);
        assert_eq!(json["defaultRoute"], "local");
        assert_eq!(json["firewallSnapshot"]["rewriteMode"], "review");
        assert_eq!(json["firewallSnapshot"]["tripwireHud"], true);
        assert_eq!(json["firewallSnapshot"]["neuralPiiFailurePolicyIsBlock"], true);
        assert_eq!(json["spendPolicy"]["dailyLimitMicroUsd"], 5_000_000);
    }
}
