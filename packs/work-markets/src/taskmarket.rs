//! Headless Taskmarket controller/lifecycle helpers, browse/lookup/detail fetch engine,
//! submission/queue decoders, phase/chain labels, and deliverable revision formatting for
//! `cloak-pack-work-markets`.

use crate::catalog::{MarketRowData, row_from_taskmarket_detail, row_from_taskmarket_summary};
use chrono::Utc;
use cloak_core::credentials::EncryptedCredentialStore;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::spend_guard::SpendPolicy;
use cloak_core::storage::SecretStore;
use cloak_core::taskmarket::{
    self as tm, DirectApiAdapter, DraftTaskRequestInput, OpKind, OpPhase, PrepareOpRequest,
    RichTaskDetail, RichTaskSummary, StagedArtifact, TASKMARKET_NETWORKS, TapStatusSummary,
    TaskCheckSpec, TaskFilter, TaskRequestDraft, TaskmarketAdapter, TaskmarketController,
    TaskmarketDispatchCtx, TaskmarketDispatchError, TaskmarketOperation, TaskmarketSnapshot,
    WalletBalanceSummary, dispatch_taskmarket_action, parse_rich_task_detail_with_context,
    task_link_target, validate_taskmarket_path_id,
};
use cloak_core::vault::WalletKind;
use cloak_pack_sdk::json_util::vs;
use cloak_pack_sdk::path_safety::{format_bytes, plural};
use serde_json::{Value, json};
use std::fmt::Display;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const MAX_GPUI_DELIVERABLE_BYTES: usize = 524_288_000;
pub const REUSABLE_CLOAK_WALLETS: &[WalletKind] = &[
    WalletKind::Venice,
    WalletKind::Surplus,
    WalletKind::Tempo,
    WalletKind::OpenGradient,
];

pub enum TaskmarketWalletSetup {
    CreateDedicated(cloak_core::credentials::NewWalletBackup),
    ReuseCloak(WalletKind),
    ImportHex(String),
}

#[derive(Debug, Clone)]
pub enum TaskmarketTapAction {
    Status { refresh_remote: bool },
    Enrol,
    Poll { session_id: Option<String> },
    RemoveKey,
}

#[derive(Debug, Clone)]
pub struct TaskmarketRuntimePosture {
    pub data_dir: PathBuf,
    pub profile: SecurityProfile,
    pub offline: bool,
    pub tor_port: Option<u16>,
    pub tor_unix: Option<String>,
    pub service_generation: u64,
    pub policy_epoch: u64,
}

fn s_err<T, E: Display>(r: Result<T, E>) -> Result<T, String> {
    r.map_err(|e| e.to_string())
}

pub fn parse_tor_endpoint(raw: &str) -> (Option<u16>, Option<String>) {
    raw.strip_prefix("socks5h://127.0.0.1:")
        .or_else(|| raw.strip_prefix("socks5://127.0.0.1:"))
        .and_then(|s| s.parse::<u16>().ok())
        .map_or_else(|| (None, Some(raw.to_owned())), |p| (Some(p), None))
}

pub fn guess_deliverable_mime(file_name: &str) -> &'static str {
    const MAP: &[(&str, &str)] = &[
        ("json", "application/json"),
        ("csv", "text/csv"),
        ("md", "text/markdown"),
        ("txt", "text/plain"),
        ("log", "text/plain"),
        ("png", "image/png"),
        ("jpg", "image/jpeg"),
        ("jpeg", "image/jpeg"),
        ("webp", "image/webp"),
        ("gif", "image/gif"),
        ("mp4", "video/mp4"),
        ("m4v", "video/mp4"),
        ("mov", "video/quicktime"),
        ("webm", "video/webm"),
        ("mp3", "audio/mpeg"),
        ("wav", "audio/wav"),
        ("m4a", "audio/mp4"),
        ("zip", "application/zip"),
        ("pdf", "application/pdf"),
    ];
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    ext.as_deref()
        .and_then(|e| MAP.iter().find(|(k, _)| *k == e).map(|(_, v)| *v))
        .unwrap_or("application/octet-stream")
}

pub fn open_controller(
    rt: &TaskmarketRuntimePosture,
    via_tor: Option<bool>,
    ro: bool,
) -> Result<TaskmarketController, String> {
    let mut ctrl = s_err(if ro {
        TaskmarketController::open_readonly(rt.data_dir.clone())
    } else {
        TaskmarketController::open(rt.data_dir.clone())
    })?;
    ctrl.config.security_profile = if rt.offline {
        SecurityProfile::LocalOnly
    } else {
        rt.profile
    };
    if let Some(flag) = via_tor {
        ctrl.config.require_tor = flag;
    }
    (ctrl.config.tor_socks_port, ctrl.config.tor_socks_unix_path) =
        (rt.tor_port, rt.tor_unix.clone());
    Ok(ctrl)
}

pub async fn resume_op(
    ctrl: &mut TaskmarketController,
    op_id: Uuid,
) -> Result<TaskmarketOperation, String> {
    let cap = ctrl
        .journal
        .get(op_id)
        .map_or(0, |o| o.approved_max_micro_usd);
    let adp = s_err(ctrl.build_adapter(cap))?;
    s_err(ctrl.resume_operation(op_id, adp.as_ref(), None).await)
}

pub fn available_cloak_wallets_in(data_dir: &Path) -> Vec<(WalletKind, String)> {
    let path = data_dir.join("credentials.enc");
    let Ok(Some(bytes)) = EncryptedCredentialStore::read_sealed_if_present(&path) else {
        return Vec::new();
    };
    let Ok(store) =
        EncryptedCredentialStore::open_from_bytes(&path, SecretStore::new(data_dir), &bytes)
    else {
        return Vec::new();
    };
    REUSABLE_CLOAK_WALLETS
        .iter()
        .filter_map(|&k| {
            let a = store.wallet_address_for_kind(k)?.trim();
            (!a.is_empty()).then(|| (k, a.to_owned()))
        })
        .collect()
}

pub fn setup_wallet_in(
    ctrl: &mut TaskmarketController,
    data_dir: &Path,
    setup: TaskmarketWalletSetup,
    enable_taskmarket: bool,
) -> Result<TaskmarketSnapshot, String> {
    match setup {
        TaskmarketWalletSetup::CreateDedicated(backup) => {
            s_err(ctrl.create_wallet_with_backup(backup))?
        }
        TaskmarketWalletSetup::ReuseCloak(kind) => {
            let p = data_dir.join("credentials.enc");
            let store = s_err(EncryptedCredentialStore::open(
                &p,
                SecretStore::new(data_dir),
            ))?;
            let key = store
                .wallet_private_key_for_kind(kind)
                .map(str::to_owned)
                .ok_or_else(|| {
                    format!(
                        "No {} wallet is stored in this Cloak profile yet.",
                        kind.title()
                    )
                })?;
            s_err(ctrl.reuse_cloak_wallet(key))?
        }
        TaskmarketWalletSetup::ImportHex(raw) => s_err(ctrl.import_dedicated_wallet(raw))?,
    };
    if enable_taskmarket && !ctrl.config.enabled {
        s_err(ctrl.update_config(tm::TaskmarketConfigPatch {
            enabled: Some(true),
            ..Default::default()
        }))?;
    }
    Ok(ctrl.snapshot())
}

pub async fn fetch_wallet_balance_for(
    ctrl: &TaskmarketController,
    rt: &TaskmarketRuntimePosture,
    via_tor: bool,
) -> Result<WalletBalanceSummary, String> {
    let addr = ctrl
        .config
        .wallet
        .wallet_address
        .as_deref()
        .filter(|a| !a.trim().is_empty())
        .ok_or("Set up a Taskmarket wallet first to check balances.")?;
    s_err(
        tm::fetch_wallet_balance_with_unix(
            ctrl.config.chain_id,
            addr,
            rt.profile,
            rt.tor_port,
            rt.tor_unix.as_deref(),
            via_tor,
            None,
        )
        .await,
    )
}

pub async fn run_tap_action_on(
    ctrl: &mut TaskmarketController,
    action: TaskmarketTapAction,
) -> Result<TapStatusSummary, String> {
    use TaskmarketTapAction as A;
    s_err(match action {
        A::Status { refresh_remote } => ctrl.tap_status(refresh_remote, None).await,
        A::Enrol => {
            let signer = s_err(ctrl.load_vault_signer())?
                .ok_or("Create or reuse a Taskmarket wallet before starting Visa TAP enrolment.")?;
            ctrl.tap_enrol(&signer, None).await
        }
        A::Poll { session_id } => ctrl.tap_poll_enrolment(session_id.as_deref(), None).await,
        A::RemoveKey => ctrl.tap_remove_key(),
    })
}

pub fn stage_file_on(
    ctrl: &mut TaskmarketController,
    data_dir: &Path,
    task_id: &str,
    source_path: &Path,
    role: &str,
    scrub_metadata: bool,
    extra_private_terms: Vec<String>,
) -> Result<StagedArtifact, String> {
    let (safe, bytes) = s_err(tm::read_safe_mcp_staging_bytes(
        data_dir,
        source_path,
        MAX_GPUI_DELIVERABLE_BYTES,
        false,
    ))?;
    let name = safe
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.trim().is_empty())
        .ok_or("Selected file has no valid filename.")?
        .to_owned();
    let mime = guess_deliverable_mime(&name);
    let mut checks = vec![TaskCheckSpec::FileSizeBounds {
        min_bytes: 1,
        max_bytes: MAX_GPUI_DELIVERABLE_BYTES as u64,
    }];
    if mime == "application/json" {
        checks.push(TaskCheckSpec::JsonValid);
    }
    ctrl.config.private_terms.extend(extra_private_terms);
    s_err(ctrl.stage_artifact_bytes_with_options(
        task_id,
        &bytes,
        &name,
        mime,
        role,
        &checks,
        &[],
        scrub_metadata,
    ))
}

pub async fn approve_and_execute_op_on(
    ctrl: &mut TaskmarketController,
    op_id: Uuid,
    artifact_id: Option<&str>,
    spend_policy: &SpendPolicy,
) -> Result<TaskmarketOperation, String> {
    let approved = match ctrl.journal.get(op_id).cloned() {
        Some(mut op) if op.phase == OpPhase::Approved => {
            if op.approval_expires_at.is_some_and(|e| Utc::now() >= e) || !op.biometric_verified {
                op.phase = OpPhase::Prepared;
                (
                    op.approved_by_human,
                    op.biometric_verified,
                    op.approved_at,
                    op.approval_expires_at,
                ) = (false, false, None, None);
                s_err(ctrl.journal.upsert_and_persist(op))?;
                s_err(ctrl.approve_op_with_biometric(op_id, artifact_id, true))?
            } else {
                op
            }
        }
        _ => s_err(ctrl.approve_op_with_biometric(op_id, artifact_id, true))?,
    };
    let signer = s_err(ctrl.load_vault_signer())?
        .ok_or("No Taskmarket wallet configured in vault; create or reuse one first.")?;
    let adp = s_err(ctrl.build_adapter(approved.approved_max_micro_usd))?;
    s_err(
        ctrl.execute_op(op_id, adp.as_ref(), &signer, None, spend_policy)
            .await,
    )
}

pub async fn reconcile_all_ops_on(
    ctrl: &mut TaskmarketController,
) -> Result<Vec<TaskmarketOperation>, String> {
    let ids: Vec<Uuid> = ctrl
        .snapshot()
        .operations
        .into_iter()
        .filter(|o| {
            matches!(
                o.phase,
                OpPhase::Reconciling
                    | OpPhase::Dispatched
                    | OpPhase::PaymentSigned
                    | OpPhase::ChallengeRequested
            )
        })
        .map(|o| o.op_id)
        .collect();
    let total = ids.len();
    let mut out = Vec::with_capacity(total);
    for id in ids {
        if let Ok(op) = resume_op(ctrl, id).await {
            out.push(op);
        }
    }
    if out.len() != total {
        let missed = total - out.len();
        return Err(format!(
            "Couldn’t check {missed} of {total} operations. Review Activity before trying again."
        ));
    }
    Ok(out)
}

pub fn draft_and_prepare_task_on(
    ctrl: &mut TaskmarketController,
    data_dir: &Path,
    input: DraftTaskRequestInput,
    fee_ceiling_micro_usd: u64,
    extra_private_terms: Vec<String>,
) -> Result<(TaskRequestDraft, Option<TaskmarketOperation>), String> {
    ctrl.config.private_terms.extend(extra_private_terms);
    let draft = s_err(ctrl.draft_task_request(input, None, false, data_dir, &[]))?;
    let op = s_err(
        draft
            .ready_to_propose
            .then(|| {
                ctrl.prepare_create_task_from_draft(&draft.draft_id, fee_ceiling_micro_usd, None)
            })
            .transpose(),
    )?;
    Ok((draft, op))
}

pub fn is_hex_id(raw: &str) -> bool {
    let hex = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X"));
    hex.is_some_and(|h| (32..=64).contains(&h.len()) && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn is_exact_hex_id(id: &str) -> bool {
    id.len() == 66
        && (id.starts_with("0x") || id.starts_with("0X"))
        && id[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn task_url(api_base: &str, id: &str) -> String {
    let origin = TASKMARKET_NETWORKS
        .iter()
        .find(|n| n.api_base_url == api_base)
        .map_or("https://taskmarket.dev", |n| n.web_origin);
    format!("{origin}/tasks/{id}")
}

pub fn file_revision(art: &StagedArtifact) -> String {
    let revision = art.artifact_id.chars().take(8).collect::<String>();
    let hash = art.frozen_sha256.chars().take(12).collect::<String>();
    format!(
        "Revision {revision} · SHA-256 {hash}… · {}",
        format_bytes(art.size_bytes)
    )
}

#[derive(Debug, Clone)]
pub enum TaskLookup {
    DirectId {
        id: String,
        link_base: Option<&'static str>,
        canonical_url: Option<String>,
    },
    ReferenceCode {
        code: String,
        link_base: Option<&'static str>,
    },
}

impl TaskLookup {
    pub fn display_label(&self) -> &str {
        match self {
            Self::DirectId { id, .. } => id,
            Self::ReferenceCode { code, .. } => code,
        }
    }

    pub fn canonical_input(&self) -> String {
        match self {
            Self::DirectId {
                canonical_url, id, ..
            } => canonical_url.as_ref().unwrap_or(id).clone(),
            Self::ReferenceCode { code, link_base } => {
                link_base.map_or_else(|| code.clone(), |base| task_url(base, code))
            }
        }
    }

    pub fn matches_row(&self, row_id: &str, ref_code: Option<&str>) -> bool {
        let value = match self {
            Self::DirectId { .. } => Some(row_id),
            Self::ReferenceCode { .. } => ref_code,
        };
        value.is_some_and(|v| v.eq_ignore_ascii_case(self.display_label()))
    }
}

pub fn extract_task_lookup(raw: &str) -> Option<TaskLookup> {
    let is_code = |s: &str| {
        (8..=24).contains(&s.len())
            && s.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("TSK-"))
            && s[4..].bytes().all(|b| b.is_ascii_alphanumeric())
    };
    let mut tokens = raw
        .split_whitespace()
        .flat_map(|s| s.split("]("))
        .map(|w| w.trim_matches(|c: char| "()[]<>\"',.;!?:".contains(c)));
    let link = tokens.clone().find_map(|t| {
        let page = t.strip_prefix("https://").unwrap_or(t);
        let (host, path) = page.split_once("/tasks/")?;
        let host = host.strip_prefix("www.").unwrap_or(host);
        let net = TASKMARKET_NETWORKS
            .iter()
            .find(|n| n.web_origin.strip_prefix("https://") == Some(host))?;
        let path = path.split(['?', '#']).next()?.trim_end_matches('/');
        let (id, tab) = path.split_once('/').unwrap_or((path, ""));
        match tab {
            "" | "submissions" | "brief" | "entries" | "activity" | "bids" | "pitches" => Some((
                validate_taskmarket_path_id("taskId", id).ok()?,
                Some(net.api_base_url),
            )),
            _ => None,
        }
    });
    let (id, link_base) = link.or_else(|| {
        let bare = tokens
            .clone()
            .find(|s| is_code(s))
            .or_else(|| tokens.find(|s| is_exact_hex_id(s)))?;
        Some((bare, None))
    })?;
    if is_code(id) {
        return Some(TaskLookup::ReferenceCode {
            code: id.to_ascii_uppercase(),
            link_base,
        });
    }
    let mut id = id.to_owned();
    if is_hex_id(&id) {
        id.make_ascii_lowercase();
    }
    let canonical_url = link_base.map(|base| task_url(base, &id));
    Some(TaskLookup::DirectId {
        id,
        link_base,
        canonical_url,
    })
}

pub fn brief_expects_video(description: &str) -> bool {
    let text = description.to_ascii_lowercase();
    text.contains("horizontal video")
        || text.contains("1920")
        || [".mp4", "mp4 format", "video/mp4", ".mov"]
            .iter()
            .any(|s| text.contains(*s))
}

#[derive(Debug, Clone)]
pub enum TaskmarketFetchOp {
    RefreshAll(String),
    Search(String),
    Detail {
        task_id: String,
        link: String,
        expected_chain_id: Option<u64>,
    },
    HighlightedOnly,
}

#[derive(Default)]
pub struct TaskmarketFetchRawOutcome {
    pub query: String,
    pub rows: Option<Vec<MarketRowData>>,
    pub resolved_detail: Option<MarketRowData>,
    pub resolved_raw: Option<RichTaskDetail>,
    pub is_direct_lookup: bool,
    pub tap_state: Option<(bool, bool)>,
    pub highlighted: Option<Vec<MarketRowData>>,
    pub highlighted_partial_error: Option<String>,
    pub notice: Option<String>,
    pub error: Option<String>,
}

impl TaskmarketFetchRawOutcome {
    fn err(msg: String) -> Self {
        Self {
            error: Some(msg),
            ..Self::default()
        }
    }

    fn detail(row: MarketRowData, raw: RichTaskDetail, direct: bool) -> Self {
        let id = &row.id;
        let mut out = Self::default();
        if row.flagged_untrusted {
            out.error = Some(format!(
                "Loaded {id}, but safety checks flagged prompt-injection or secret patterns. Agent handoff blocked."
            ));
        } else {
            let label = raw.summary.reference_code.as_deref().unwrap_or(id);
            out.notice = Some(format!("Loaded the full Taskmarket brief for {label}."));
        }
        out.is_direct_lookup = direct;
        out.rows = direct.then(|| vec![row.clone()]);
        out.resolved_raw = Some(raw);
        out.resolved_detail = Some(row);
        out
    }
}

fn parse_tasks_val(val: &Value, src: &str) -> Vec<MarketRowData> {
    let tasks: Vec<RichTaskSummary> = val
        .get("tasks")
        .and_then(|tasks| serde::Deserialize::deserialize(tasks).ok())
        .unwrap_or_default();
    tasks
        .iter()
        .map(|s| row_from_taskmarket_summary(s, "", src))
        .collect()
}

async fn dispatch_tm(
    ctrl: &mut TaskmarketController,
    dir: &Path,
    act: &str,
    params: Value,
) -> Result<Value, String> {
    let ctx = TaskmarketDispatchCtx::default();
    dispatch_taskmarket_action(ctrl, dir, act, params, &ctx)
        .await
        .map_err(|e| match e {
            TaskmarketDispatchError::InvalidParams(m) => m,
            TaskmarketDispatchError::Core(err) => err.to_string(),
        })?
        .ok_or_else(|| format!("Taskmarket action '{act}' returned no result."))
}

fn tm_read_adapter(
    ctrl: &TaskmarketController,
    link_base: Option<&str>,
) -> Result<Box<dyn TaskmarketAdapter>, String> {
    let Some(base) = link_base else {
        return s_err(ctrl.build_adapter(0));
    };
    let cfg = &ctrl.config;
    let adapter = s_err(DirectApiAdapter::new_with_unix(
        base,
        cfg.security_profile,
        cfg.tor_socks_port,
        cfg.tor_socks_unix_path.as_deref(),
        cfg.require_tor,
    ))?;
    Ok(Box::new(adapter))
}

async fn fetch_tm_detail(
    ctrl: &TaskmarketController,
    id: &str,
    link: Option<(&str, &str)>,
) -> Result<(MarketRowData, RichTaskDetail), String> {
    let norm_id = if is_exact_hex_id(id) {
        id.to_ascii_lowercase()
    } else {
        id.to_owned()
    };
    let base = link.map(|(_, base)| base);
    let raw = s_err(
        tm_read_adapter(ctrl, base)?
            .get_task(&norm_id, ctrl.resolve_read_auth(None).as_ref())
            .await,
    )?;
    if raw.is_null() {
        return Err(format!("Task not found on Taskmarket for {id}."));
    }
    let mut detail = parse_rich_task_detail_with_context(
        &raw,
        Utc::now(),
        ctrl.event_feed.unlocked_private_task_ids.contains(&norm_id),
        ctrl.local_tap_state().0,
    );
    if is_exact_hex_id(&detail.summary.id) {
        detail.summary.id.make_ascii_lowercase();
    }
    if detail.summary.id != norm_id {
        return Err(format!("Taskmarket returned a different task for {id}."));
    }
    if let Some((url, base)) = link {
        detail.summary.settlement.web_url = if id == norm_id {
            url.to_owned()
        } else {
            task_url(base, &norm_id)
        };
    }
    let row = row_from_taskmarket_detail(&detail, base.unwrap_or("Taskmarket Detail"));
    Ok((row, detail))
}

async fn resolve_tm_lookup(
    ctrl: &TaskmarketController,
    lookup: &TaskLookup,
) -> Result<(MarketRowData, RichTaskDetail), String> {
    match lookup {
        TaskLookup::DirectId {
            id,
            link_base,
            canonical_url,
        } => fetch_tm_detail(ctrl, id, canonical_url.as_deref().zip(*link_base)).await,
        TaskLookup::ReferenceCode { code, link_base } => {
            let filter = TaskFilter {
                chain_id: None,
                q: Some(code.clone()),
                limit: Some(10),
                ..TaskFilter::default()
            };
            let raw = s_err(
                tm_read_adapter(ctrl, *link_base)?
                    .list_tasks(&filter, ctrl.resolve_read_auth(None).as_ref())
                    .await,
            )?;
            let id = raw
                .get("tasks")
                .and_then(Value::as_array)
                .and_then(|tasks| {
                    tasks.iter().find(|t| {
                        t["referenceCode"]
                            .as_str()
                            .is_some_and(|r| r.eq_ignore_ascii_case(code))
                    })
                })
                .and_then(|t| t["id"].as_str())
                .ok_or_else(|| format!("No Taskmarket task found for {code}."))?;
            let id = s_err(validate_taskmarket_path_id("taskId", id))?;
            let url = link_base.map(|base| task_url(base, id));
            let (mut row, mut detail) =
                fetch_tm_detail(ctrl, id, url.as_deref().zip(*link_base)).await?;
            if detail
                .summary
                .reference_code
                .as_ref()
                .is_some_and(|r| !r.eq_ignore_ascii_case(code))
            {
                return Err(format!(
                    "Taskmarket returned a different reference for {code}."
                ));
            }
            if detail.summary.reference_code.is_none() {
                detail.summary.reference_code = Some(code.clone());
                row = row_from_taskmarket_detail(&detail, link_base.unwrap_or("Taskmarket Detail"));
            }
            Ok((row, detail))
        }
    }
}

async fn fetch_tm_browse(
    ctrl: &mut TaskmarketController,
    dir: &Path,
    q: &str,
) -> Result<Vec<MarketRowData>, String> {
    let mut f = json!({ "limit": 50 });
    if q.trim().is_empty() {
        f["status"] = json!("open");
    } else {
        f["q"] = json!(q.trim());
    }
    let val = dispatch_tm(
        ctrl,
        dir,
        "browse_tasks",
        json!({ "filter": f, "bypassCache": true }),
    )
    .await?;
    Ok(parse_tasks_val(&val, "Taskmarket Search"))
}

pub async fn execute_taskmarket_op(
    op: TaskmarketFetchOp,
    dir: PathBuf,
    profile: SecurityProfile,
    tor_port: Option<u16>,
    tor_unix: Option<String>,
    require_tor: bool,
) -> TaskmarketFetchRawOutcome {
    let mut ctrl = match TaskmarketController::open_readonly(dir.clone()) {
        Ok(c) => c,
        Err(e) => return TaskmarketFetchRawOutcome::err(format!("Taskmarket unavailable: {e}")),
    };
    ctrl.config.security_profile = profile;
    ctrl.config.require_tor = require_tor;
    ctrl.config.tor_socks_port = tor_port;
    ctrl.config.tor_socks_unix_path = tor_unix;
    let refresh = matches!(op, TaskmarketFetchOp::RefreshAll(_));
    let load_highlighted = refresh || matches!(op, TaskmarketFetchOp::HighlightedOnly);
    let mut out = TaskmarketFetchRawOutcome::default();
    match op {
        TaskmarketFetchOp::Detail {
            task_id,
            link,
            expected_chain_id,
        } => {
            let result = if let Some((base, id)) = task_link_target(&link) {
                fetch_tm_detail(&ctrl, &id, Some((&link, base))).await
            } else {
                if let Some(cid) = expected_chain_id {
                    ctrl.config.chain_id = cid;
                }
                fetch_tm_detail(&ctrl, &task_id, None).await
            };
            out = match result {
                Ok((r, _))
                    if r.id != task_id
                        && !(is_exact_hex_id(&task_id) && r.id.eq_ignore_ascii_case(&task_id)) =>
                {
                    TaskmarketFetchRawOutcome::err(format!(
                        "Task detail mismatch: expected {task_id}, received {}.",
                        r.id
                    ))
                }
                Ok((r, _)) if expected_chain_id.is_some_and(|exp| r.chain_id != Some(exp)) => {
                    let exp = expected_chain_id.unwrap_or(0);
                    let got = r
                        .chain_id
                        .map_or_else(|| "none".into(), |c| format!("chain {c}"));
                    TaskmarketFetchRawOutcome::err(format!(
                        "Task network mismatch for {task_id}: expected chain {exp}, received {got}.",
                    ))
                }
                Ok((row, raw)) => TaskmarketFetchRawOutcome::detail(row, raw, false),
                Err(e) => TaskmarketFetchRawOutcome::err(format!(
                    "Could not load full task brief for {task_id}: {e}"
                )),
            };
        }
        TaskmarketFetchOp::Search(query) | TaskmarketFetchOp::RefreshAll(query) => {
            let lookup = extract_task_lookup(&query);
            let result = if let Some(lookup) = &lookup {
                resolve_tm_lookup(&ctrl, lookup)
                    .await
                    .map(|(row, raw)| TaskmarketFetchRawOutcome::detail(row, raw, true))
            } else {
                fetch_tm_browse(&mut ctrl, &dir, &query).await.map(|rows| {
                    TaskmarketFetchRawOutcome {
                        rows: Some(rows),
                        ..Default::default()
                    }
                })
            };
            out = result.unwrap_or_else(|e| {
                let action = if refresh {
                    "Browse failed"
                } else if lookup.is_some() {
                    "Could not open Taskmarket task"
                } else {
                    "Could not search Taskmarket"
                };
                TaskmarketFetchRawOutcome::err(format!("{action}: {e}"))
            });
            if let Some(rows) = &out.rows
                && lookup.is_none()
            {
                let n = plural(rows.len(), "task", "tasks");
                out.notice = Some(match (refresh, rows.is_empty()) {
                    (true, true) => "Taskmarket synced: no open listings matched.".into(),
                    (true, false) => format!("Taskmarket synced: {n} loaded."),
                    (false, false) => format!("Loaded {n} from Taskmarket."),
                    (false, true) if query.is_empty() => {
                        "No live Taskmarket listings available right now.".into()
                    }
                    (false, true) => format!("No tasks matched \"{query}\"."),
                });
            }
            out.query = query;
        }
        TaskmarketFetchOp::HighlightedOnly => {}
    }
    let configured_chain = ctrl.config.chain_id;
    if let Some(chain) = out.resolved_detail.as_ref().and_then(|r| r.chain_id) {
        ctrl.config.chain_id = chain;
    }
    out.tap_state = Some(ctrl.local_tap_state());
    ctrl.config.chain_id = configured_chain;
    if !load_highlighted {
        return out;
    }
    match dispatch_tm(&mut ctrl, &dir, "highlighted_tasks", json!({})).await {
        Ok(val) => {
            let rows: Vec<MarketRowData> = parse_tasks_val(&val, "Highlighted Taskmarket")
                .into_iter()
                .filter(|r| {
                    r.chain_id == Some(configured_chain)
                        && !r.flagged_untrusted
                        && r.public_brief
                            .as_ref()
                            .is_none_or(|b| !b.is_expired() && !b.is_closed_or_inactive())
                })
                .collect();
            if !refresh {
                out.notice = Some(if rows.is_empty() {
                    format!(
                        "No open highlighted tasks right now on {}.",
                        chain_display_name(configured_chain)
                    )
                } else {
                    format!(
                        "Loaded {} open highlighted listing(s) on {}.",
                        rows.len(),
                        chain_display_name(configured_chain)
                    )
                });
            }
            out.highlighted = Some(rows);
            out.highlighted_partial_error = vs(&val, &["error"]);
        }
        Err(e) => {
            out.error = Some(match out.error {
                Some(previous) => format!("{previous} · Highlighted failed: {e}"),
                None if refresh => format!("Highlighted failed: {e}"),
                None => format!("Could not load highlighted tasks: {e}"),
            });
            out.highlighted_partial_error = Some(e);
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct TaskmarketSubmissionRow {
    pub submission_id: String,
    pub worker_address: Option<String>,
    pub status: String,
    pub reference_code: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TaskmarketQueueItem {
    pub title: String,
    pub detail: String,
    pub task_id: Option<String>,
}

fn json_items<'a>(val: &'a Value, keys: &[&str]) -> &'a [Value] {
    keys.iter()
        .find_map(|k| val.get(*k)?.as_array())
        .or_else(|| val.as_array())
        .map_or(&[], Vec::as_slice)
}

pub fn parse_submission_rows(val: &Value) -> Vec<TaskmarketSubmissionRow> {
    json_items(val, &["submissions"])
        .iter()
        .filter_map(|item| {
            Some(TaskmarketSubmissionRow {
                submission_id: vs(item, &["submissionId", "id"])?,
                worker_address: vs(item, &["workerAddress", "worker"]),
                status: vs(item, &["status"]).unwrap_or_else(|| "submitted".into()),
                reference_code: vs(item, &["referenceCode"]),
            })
        })
        .collect()
}

pub fn parse_action_queue_items(val: &Value) -> Vec<TaskmarketQueueItem> {
    json_items(val, &["items", "actions", "pendingActions"])
        .iter()
        .take(25)
        .map(|item| {
            let kind =
                vs(item, &["action", "kind", "type"]).unwrap_or_else(|| "Pending action".into());
            let task_id = vs(item, &["taskId", "task_id"]);
            let detail = vs(item, &["reason", "summary", "status"])
                .unwrap_or_else(|| "Awaiting action on Taskmarket".into());
            let title = match &task_id {
                Some(tid) => format!("{kind} · {tid}"),
                None => kind,
            };
            TaskmarketQueueItem {
                title,
                detail,
                task_id,
            }
        })
        .collect()
}

pub const fn op_phase_label(phase: OpPhase) -> &'static str {
    match phase {
        OpPhase::Prepared => "Awaiting approval",
        OpPhase::Approved => "Approved",
        OpPhase::ChallengeRequested => "Challenge requested",
        OpPhase::PaymentSigned => "Payment signed",
        OpPhase::Dispatched => "Dispatched",
        OpPhase::Reconciling => "Reconciling",
        OpPhase::Completed => "Completed",
        OpPhase::Failed => "Failed",
        OpPhase::Cancelled => "Cancelled",
    }
}

pub fn chain_display_name(chain_id: u64) -> &'static str {
    TASKMARKET_NETWORKS
        .iter()
        .find(|n| n.chain_id == chain_id)
        .map_or("Unknown chain", |n| n.display_name)
}

pub fn prep_req(
    kind: OpKind,
    task_id: Option<String>,
    body: Value,
    fee_ceiling_micro_usd: u64,
) -> PrepareOpRequest {
    PrepareOpRequest {
        kind,
        task_id,
        worker_address: None,
        submission_id: None,
        artifact_id: None,
        artifact_ids: Vec::new(),
        body,
        escrow_micro_usd: 0,
        fee_ceiling_micro_usd,
    }
}

pub fn split_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect()
}
