//! State machine for `WorkWorkbenchView` with monotonic `(generation, revision)` tokens,
//! explicit `is_visible` pause/resume lifecycle, typed `apply_sub_route`, unconditional
//! `LocalOnly`/`Offline`/lock teardown with in-flight HTTP abort, real `0.11.5` `cloak_core`
//! Taskmarket `browse_tasks` / `highlighted_tasks` / `get_task_link` dispatch, honest live Tor
//! detection (never hardcoding port 9050), Work -> Chat -> Work handoff, and zero `Normal`-mode
//! fabricated rows.

use super::antseed_cockpit::{AntseedCockpitState, probe_antseed_buyer_http};
use super::bio_viewer::BioViewerState;
use super::darkbloom::{
    DarkbloomState, DarkbloomUiSettings, LeaseKind, darkbloom_model_to_work_row,
    is_apple_silicon_host, probe_darkbloom_running_blocking,
};
use super::pearl::PearlWorkbenchState;
use super::pick;
use super::schema::{
    ActionBlocker, ActionGraphInput, ArkhaiSubTab, IsolatedTaskmarketDraft, LiveLoadState,
    WorkItemRow, WorkProposalDrawer, WorkTabId, arkhai_stage_label, build_work_rows,
    check_visa_tempo_collision, evaluate_action_graph, is_arkhai_deal_in_flight,
};
use super::shell::app_shell::{
    WorkAsyncSlot, WorkNotices, WorkPosture, jb, js, obj, session_cloud_allowed,
    spawn_blocking_guarded, text_or, vb, vs, vu,
};
use super::taskmarket::{
    TaskLookup, TaskmarketAgentHandoff, brief_expects_video, extract_task_lookup,
};
use crate::spheres::local::{LocalUiState, local_ui_entity};
use crate::spheres::settings::SettingsAnchor;
use crate::state::{
    AbortSlot, AppSession, CancelTask, CloakSphere, GuardToken, HostReadOnlyStore, spawn_guarded,
};
use crate::workspace::WorkspaceWindow;
use cloak_core::agents::{
    DetectedCodingTool, HarnessLaunchMode, LocalToolDetector, build_harness_launch_plan,
};
use cloak_core::antseed_mcp::{
    AntseedOperationalHealthSnapshot, AntseedVerifierStatus, dispatch_antseed_mcp_tool,
    repair_antseed_verifier_pinned,
};
use cloak_core::app_platform::{
    DomainMcpCallContext, EgressTransport, MalibuHostJournal, MalibuHostProposal,
    dispatch_domain_mcp_tool_sync, evaluate_egress_policy, read_bounded_json, reject_symlink_path,
};
use cloak_core::arkhai::identity::{ensure_identity, load_signer, rotate_identity};
use cloak_core::arkhai::registry::clear_live_orderbook_cache;
use cloak_core::arkhai::{
    AgentDealProposal, AlkahestDeal, AlkahestStage, ArkhaiGpu, ArkhaiJournal, ArkhaiNetwork,
    ArkhaiSnapshot, ComputeIntentRequest, ComputeRouteRecommendation, CreateDealRequest,
    DEFAULT_ARKHAI_REGISTRY_URL, HardwareProbeInput, LiveOrderbookSnapshot, QuoteExtractionResult,
    ScmDiscoveryContext, ScmDiscoveryQuery, ScmDomainKind, ScmRegistryEntry,
    build_ephemeral_node_spec, build_shielded_funding_plan, discover_registries,
    evaluate_arkhai_network_posture, extract_and_scrub_quotes, format_usd_cents,
    route_compute_intent, verify_arkhai_contract,
};
use cloak_core::imd::journal::ImdJournalState;
use cloak_core::imd::models::{ImdCapabilityMatrix, ImdRoute, ImdWatchEntry};
use cloak_core::imd::paid_flow::ImdRequestProposal;
use cloak_core::imd::{CachedImdSnapshot, ImdController, ImdInspectReply, ImdPolicyInput};
use cloak_core::notebooks::{
    MarimoHubConfig, NotebookDocument, NotebookService, NotebookTemplateKind, build_template_cells,
    check_wasm_compatibility, load_hub_config, render_marimo_source,
};
use cloak_core::pearl::{
    PearlConnectionProfile, PearlError, PearlMcpDispatchContext, PearlPersistedState,
    PearlResidency, PearlSpendSummary, clear_pearl_receipts_preserving_spend,
    evaluate_pearl_readiness, has_stored_pearl_api_key, mutate_pearl_state,
    pearl_active_spend_summary, pearl_reset_session_spend, pearl_state_path, pearl_utc_day,
    validate_custom_base_url,
};
#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
use cloak_core::pearl::{PearlReceiptInput, PearlUsageReceipt, record_pearl_receipt_durable};
use cloak_core::poidh::{
    PoidhCanonicalId, PoidhContractDescriptor, PoidhFeedFilter, PoidhFeedResult, PoidhLocalDraft,
    PoidhOpRecord, PoidhPinningStatus, PoidhRpcPolicy, PoidhWalletStatus, evaluate_poidh_egress,
    fetch_poidh_bounties_feed, poidh_pinning_status, poidh_v3_contract_registry,
    poidh_wallet_status, validate_proof_url,
};
use cloak_core::science::{
    ScienceController, ScienceIdentityStatus, ScienceNetworkGate, ScienceOpJournal,
    ScienceOperation, ScienceRuntimeConfig,
};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::write_owner_only_atomically;
use cloak_core::taskmarket::{
    DirectApiAdapter, RichTaskDetail, RichTaskSummary, TASKMARKET_NETWORKS, TaskFilter,
    TaskmarketAdapter, TaskmarketController, TaskmarketDispatchCtx, TaskmarketDispatchError,
    create_isolated_workspace_in, dispatch_taskmarket_action, parse_rich_task_detail_with_context,
    task_link_target, validate_taskmarket_path_id,
};
use cloak_desktop_service::{DesktopService, ServiceSnapshot};
use cloak_platform::chrome::CloakDestination;
#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
use cloak_ui_kit::pipe_parse;
use cloak_ui_kit::{BreakUiMode, capped_input, end_truncate, format_usd_micros, human_plural};
use gpui_kit::component::{
    VirtualListScrollHandle,
    input::{InputEvent, InputState},
};
use gpui_kit::*;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

pub(crate) type Cx<'a> = Context<'a, WorkWorkbenchView>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AsyncToken {
    pub generation: u64,
    pub revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AntseedSubTab {
    #[default]
    Colony,
    Network,
    Use,
    Serve,
    Ants,
}
impl AntseedSubTab {
    pub const ITEMS: &'static [(Self, &'static str)] = &[
        (Self::Colony, "Colony"),
        (Self::Network, "Network"),
        (Self::Use, "Use"),
        (Self::Serve, "Serve"),
        (Self::Ants, "ANTS"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AntseedOfferSort {
    #[default]
    Price,
    Latency,
    Name,
}
impl AntseedOfferSort {
    pub const ITEMS: &'static [(Self, &'static str)] = &[
        (Self::Price, "Price"),
        (Self::Latency, "Latency"),
        (Self::Name, "Name"),
    ];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntseedOfferSelection {
    pub offer_id: String,
    pub provider_id: String,
    pub model_id: String,
    pub label: String,
    pub price_label: String,
    pub price_micro_usd: u64,
    pub latency_ms: u32,
    pub is_free: bool,
    pub route: Option<String>,
    pub spare_capacity: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct AntseedProjectNav {
    pub active_sub_tab: AntseedSubTab,
    pub network_query: String,
    pub free_only: bool,
    pub sort: AntseedOfferSort,
    pub selected_offer: Option<AntseedOfferSelection>,
}

#[derive(Debug, Clone, Default)]
pub struct AntseedHealthReadout {
    pub health: AntseedOperationalHealthSnapshot,
    pub colony_status: Option<String>,
    pub colony_step: Option<String>,
    pub seller_step: Option<String>,
    pub colony_attestation: Option<String>,
    pub verifier: Option<AntseedVerifierStatus>,
    pub pending_proposals: usize,
    pub buyer_loopback_url: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct AntseedMarketReadout {
    pub offers: Vec<AntseedOfferSelection>,
    pub has_cache: bool,
    pub updated_at: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TaskDetailIntent {
    Inspect,
    IsolatedChat,
    AssignAgent(Option<String>),
}

#[derive(Debug, Clone)]
pub(crate) struct PendingTaskDetailRetry {
    pub row: WorkItemRow,
    pub intent: TaskDetailIntent,
    pub error: String,
}

const FLAGGED_BRIEF: &str = "Refusing isolated draft launch for flagged/untrusted task brief.";

enum TaskmarketFetchOp {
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
struct TaskmarketFetchOutcome {
    query: String,
    rows: Option<Vec<WorkItemRow>>,
    resolved_detail: Option<WorkItemRow>,
    resolved_raw: Option<RichTaskDetail>,
    is_direct_lookup: bool,
    tap_state: Option<(bool, bool)>,
    highlighted: Option<Vec<WorkItemRow>>,
    highlighted_partial_error: Option<String>,
    notice: Option<String>,
    error: Option<String>,
}
impl TaskmarketFetchOutcome {
    fn err(msg: String) -> Self {
        Self {
            error: Some(msg),
            ..Self::default()
        }
    }

    fn detail(row: WorkItemRow, raw: RichTaskDetail, direct: bool) -> Self {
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

type LoadResult<T> = Result<(T, String), String>;

#[derive(Debug, Clone)]
pub(crate) struct BioTemplatePreview {
    pub title: String,
    pub cell_count: usize,
    pub byte_len: usize,
    pub wasm_compatible: bool,
    pub wasm_note: String,
    pub source_excerpt: String,
}

#[derive(Debug, Clone)]
pub(crate) struct BioLocalReadout {
    pub notebooks: Vec<NotebookDocument>,
    pub hub_config: MarimoHubConfig,
    pub identities: Vec<ScienceIdentityStatus>,
    pub operations: Vec<ScienceOperation>,
    pub local_labs_count: usize,
    pub openlabs_drafts_count: usize,
    pub cached_research_count: usize,
    pub runtime_config: ScienceRuntimeConfig,
}

#[derive(Debug, Clone)]
pub(crate) struct PearlLocalReadout {
    pub persisted: PearlPersistedState,
    pub spend: PearlSpendSummary,
    pub has_api_key: bool,
    pub readiness_state: String,
    pub readiness_summary: String,
    pub readiness_next_step: String,
    pub blocker_count: usize,
    pub detected_tools: Vec<DetectedCodingTool>,
    pub state_file_exists: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct PoidhLocalReadout {
    pub registry: Vec<PoidhContractDescriptor>,
    pub pinning: Option<PoidhPinningStatus>,
    pub wallet: Option<PoidhWalletStatus>,
    pub ops: Vec<PoidhOpRecord>,
    pub drafts: Vec<PoidhLocalDraft>,
}

#[derive(Debug, Clone)]
pub(crate) struct ImdLocalReadout {
    pub watchlist: Vec<ImdWatchEntry>,
    pub cached_pages: BTreeMap<String, CachedImdSnapshot>,
    pub journal: ImdJournalState,
    pub proposals: Vec<ImdRequestProposal>,
    pub wallet_seal_present: bool,
    pub quarantined_items: Vec<(String, u64)>,
    pub capabilities: ImdCapabilityMatrix,
}

#[derive(Debug, Clone)]
pub(crate) struct MalibuLocalReadout {
    pub api_base: String,
    pub default_model: String,
    pub egress_allowed: bool,
    pub egress_reason: Option<String>,
    pub plaintext_boundary: String,
    pub verification_boundary: String,
    pub app_attest_boundary: String,
    pub credits_notice: String,
    pub cli_present: bool,
    pub launch_agent_present: bool,
    pub config_present: bool,
    pub install_manifest_present: bool,
    pub last_cli_version: Option<String>,
    pub last_pool_status: Option<String>,
    pub last_observed_at: Option<String>,
    pub proposals: Vec<MalibuHostProposal>,
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ImdCacheFile {
    #[serde(default)]
    pages: BTreeMap<String, CachedImdSnapshot>,
}
#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ImdProposalsFile {
    #[serde(default)]
    proposals: Vec<ImdRequestProposal>,
}

#[derive(Clone)]
pub(crate) struct ArkhaiDealStageParams {
    pub reference: String,
    pub gpu: ArkhaiGpu,
    pub gpu_count: u32,
    pub hours: u32,
    pub hourly_vm_cents: u64,
    pub fees_cents: u64,
}

pub(crate) struct ArkhaiUiState {
    pub sub_tab: ArkhaiSubTab,
    pub snapshot: LiveLoadState<ArkhaiSnapshot>,
    pub orderbook: LiveLoadState<LiveOrderbookSnapshot>,
    pub domain_filter: Option<ScmDomainKind>,
    pub route: Option<ComputeRouteRecommendation>,
    pub router_vram_gb: u32,
    pub router_hours: u32,
    pub router_private_weights: bool,
    pub router_dedicated_vm: bool,
    pub extraction: Option<QuoteExtractionResult>,
    pub sell_gpu: ArkhaiGpu,
    pub sell_hours: u32,
    pub sell_bounty_cents: u64,
    pub confirming_clear_deals: bool,
}
impl Default for ArkhaiUiState {
    fn default() -> Self {
        Self {
            sub_tab: ArkhaiSubTab::Market,
            snapshot: LiveLoadState::NotLoaded,
            orderbook: LiveLoadState::NotLoaded,
            domain_filter: None,
            route: None,
            router_vram_gb: 80,
            router_hours: 4,
            router_private_weights: false,
            router_dedicated_vm: false,
            extraction: None,
            sell_gpu: ArkhaiGpu::H200,
            sell_hours: 4,
            sell_bounty_cents: 4_000,
            confirming_clear_deals: false,
        }
    }
}

#[derive(Default)]
pub(crate) struct TaskmarketUiState {
    pub live_rows: Vec<WorkItemRow>,
    pub highlighted_rows: Vec<WorkItemRow>,
    pub resolved_details: BTreeMap<(String, Option<u64>), WorkItemRow>,
    pub resolved_details_raw: BTreeMap<String, RichTaskDetail>,
    pub detected_tools: Vec<DetectedCodingTool>,
    pub tools_loaded: bool,
    pub tap_ready: bool,
    pub tap_pending: bool,
    pub pending_lookup_query: Option<String>,
    pub last_auto_lookup: Option<String>,
    pub active_handoff: Option<TaskmarketAgentHandoff>,
    pub aux: WorkAsyncSlot,
    pub pending_detail_retry: Option<PendingTaskDetailRetry>,
    pub highlighted_partial_error: Option<String>,
    pub last_selected_id: Option<String>,
    pub last_isolated_draft: Option<IsolatedTaskmarketDraft>,
    pub wb: super::taskmarket_ops::TaskmarketWorkbenchState,
}

impl TaskmarketUiState {
    pub(super) fn highlighted_summary(&self) -> String {
        let networks = TASKMARKET_NETWORKS
            .iter()
            .filter(|n| !n.is_testnet)
            .map(|n| format!("{} ({} · {})", n.display_name, n.chain_id, n.token_symbol))
            .collect::<Vec<_>>()
            .join(" · ");
        let count = human_plural(self.highlighted_rows.len(), "listing", "listings");
        format!("{count} loaded · {networks}")
    }

    pub(super) fn assignment_hint(
        &self,
        row: Option<&WorkItemRow>,
        locked: bool,
    ) -> (bool, &'static str) {
        let last = self
            .last_isolated_draft
            .as_ref()
            .map(|draft| &draft.task_id);
        match row {
            _ if locked => (true, "Unlock Cloak to assign a task."),
            None => (true, "Select a task to assign it."),
            Some(r) if r.flagged_untrusted => {
                (true, "Assignment blocked by the brief safety check.")
            }
            Some(row) if last == Some(&row.id) => (
                false,
                "Draft prepared in isolated Local Chat (built-in) without personal AI Profile & Memory.",
            ),
            _ => (
                false,
                "Isolated Local Chat (built-in) excludes personal AI Profile & Memory.",
            ),
        }
    }

    pub(super) fn handoff_for(
        &self,
        row: &WorkItemRow,
        locked: bool,
    ) -> Option<&TaskmarketAgentHandoff> {
        self.active_handoff
            .as_ref()
            .filter(|h| !locked && !row.flagged_untrusted && h.task_id == row.id)
    }

    fn cancel_aux(&mut self) {
        self.aux.cancel();
        self.wb.cancel();
    }

    fn update_tap(&mut self, state: Option<(bool, bool)>) {
        if let Some((ready, pending)) = state {
            self.tap_ready = ready;
            self.tap_pending = pending;
            if let Some(handoff) = &mut self.active_handoff {
                handoff.tap_ready = ready;
            }
        }
    }

    fn raw_detail(&self, row: &WorkItemRow) -> Option<&RichTaskDetail> {
        self.resolved_details_raw
            .get(&row.id)
            .filter(|raw| raw.summary.chain_id == row.chain_id)
    }
}

impl TaskmarketAgentHandoff {
    pub(super) fn preview(&self) -> String {
        if let Some(command) = &self.shell_command {
            return end_truncate(command, 160);
        }
        if self.is_gui {
            return format!(
                "Open this folder in {} and paste the prompt.",
                self.tool_name
            );
        }
        "Open this folder in your agent and paste the prompt.".into()
    }
}

pub(crate) struct LocalPanelsState {
    pub antseed_via_tor: bool,
    pub antseed_require_verifier: bool,
    pub antseed_market_note: Option<(bool, String)>,
    pub antseed_verifier_note: Option<(bool, String)>,
    pub antseed_confirming_repair: Option<String>,
    pub antseed_cockpit: AntseedCockpitState,
    pub bio: LiveLoadState<BioLocalReadout>,
    pub bio_slot: WorkAsyncSlot,
    pub bio_preview: Option<BioTemplatePreview>,
    pub bio_viewer: BioViewerState,
    pub pearl: LiveLoadState<PearlLocalReadout>,
    pub pearl_wb: PearlWorkbenchState,
    pub poidh: LiveLoadState<PoidhLocalReadout>,
    pub poidh_slot: WorkAsyncSlot,
    pub poidh_feed: LiveLoadState<PoidhFeedResult>,
    pub poidh_via_tor: bool,
    pub poidh_note: Option<(bool, String)>,
    pub imd: LiveLoadState<ImdLocalReadout>,
    pub imd_live: LiveLoadState<ImdInspectReply>,
    pub imd_via_tor: bool,
    pub imd_note: Option<(bool, String)>,
    pub malibu: LiveLoadState<MalibuLocalReadout>,
}
impl Default for LocalPanelsState {
    fn default() -> Self {
        Self {
            antseed_via_tor: false,
            antseed_require_verifier: false,
            antseed_market_note: None,
            antseed_verifier_note: None,
            antseed_confirming_repair: None,
            antseed_cockpit: AntseedCockpitState::default(),
            bio: LiveLoadState::NotLoaded,
            bio_slot: WorkAsyncSlot::default(),
            bio_preview: None,
            bio_viewer: BioViewerState::default(),
            pearl: LiveLoadState::NotLoaded,
            pearl_wb: PearlWorkbenchState::default(),
            poidh: LiveLoadState::NotLoaded,
            poidh_slot: WorkAsyncSlot::default(),
            poidh_feed: LiveLoadState::NotLoaded,
            poidh_via_tor: true,
            poidh_note: None,
            imd: LiveLoadState::NotLoaded,
            imd_live: LiveLoadState::NotLoaded,
            imd_via_tor: true,
            imd_note: None,
            malibu: LiveLoadState::NotLoaded,
        }
    }
}

#[derive(Default)]
pub(crate) struct WorkLiveDots {
    pub darkbloom_running: bool,
    pub antseed_running: bool,
    pub malibu_running: bool,
    pub checked_at: Option<std::time::Instant>,
    slot: WorkAsyncSlot,
}
impl WorkLiveDots {
    fn cancel(&mut self) {
        self.slot.cancel();
    }

    pub fn clear(&mut self) {
        self.cancel();
        self.darkbloom_running = false;
        self.antseed_running = false;
        self.malibu_running = false;
        self.checked_at = None;
    }
}

fn antseed_health(dir: &Path, ctx: &DomainMcpCallContext) -> Result<AntseedHealthReadout, String> {
    let value = dispatch_antseed_mcp_tool(dir, "cloak_antseed_health", &json!({}), ctx)
        .map_err(|(_, _, message)| message)?;
    let graph = &value["actionGraph"];
    Ok(AntseedHealthReadout {
        colony_status: vs(&graph["serveColony"], &["status"]),
        colony_step: vs(&graph["serveColony"], &["ownerStep"]),
        seller_step: vs(&graph["serveP2pSeller"], &["ownerStep"]),
        colony_attestation: vs(&value["disclosures"], &["colonyAttestation"]),
        verifier: value
            .get("verifier")
            .and_then(|v| serde::Deserialize::deserialize(v).ok()),
        health: value
            .get("health")
            .and_then(|health| serde::Deserialize::deserialize(health).ok())
            .unwrap_or_default(),
        pending_proposals: vu(&value, &["pendingProposalCount"]).unwrap_or(0) as usize,
        buyer_loopback_url: vs(&value, &["buyerLoopbackUrl"])
            .unwrap_or_else(|| ANTSEED_LOOPBACK.into()),
        error: None,
    })
}

const ANTSEED_LOOPBACK: &str = "http://127.0.0.1:8377/v1";

pub(crate) fn antseed_activity(h: &AntseedOperationalHealthSnapshot) -> (bool, bool, bool) {
    let on = |v: &str| matches!(v, "on" | "outside" | "running" | "starting");
    let colony_active = matches!(
        h.colony_phase.as_str(),
        "sharing" | "starting" | "connecting" | "waiting" | "retrying"
    );
    let colony = h.external_colony_running || colony_active;
    (on(&h.buyer_state), on(&h.seller_state), colony)
}

fn is_verified_malibu_owner_socket() -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
        let dir = std::env::temp_dir().join("macprovider-cli");
        let sock = dir.join("ctl.sock");
        let Ok(dm) = std::fs::symlink_metadata(&dir) else {
            return false;
        };
        if !dm.file_type().is_dir()
            || !cloak_core::storage::unix_socket_owned_by_self(&dir)
            || (dm.mode() & 0o022) != 0
        {
            return false;
        }
        let Ok(sm) = std::fs::symlink_metadata(&sock) else {
            return false;
        };
        if !sm.file_type().is_socket()
            || !cloak_core::storage::unix_socket_owned_by_self(&sock)
            || (sm.mode() & 0o077) != 0
        {
            return false;
        }
        std::os::unix::net::UnixStream::connect(&sock).is_ok()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

pub struct WorkWorkbenchView {
    pub(crate) workspace: WeakEntity<WorkspaceWindow>,
    pub(crate) workspace_entity_id: EntityId,
    pub(crate) window_id: String,
    pub(crate) service: DesktopService,
    pub(crate) session: Entity<AppSession>,
    pub(crate) host_readonly: Entity<HostReadOnlyStore>,
    pub(crate) active_tab: WorkTabId,
    pub(crate) is_visible: bool,
    pub(crate) filter_query: String,
    search_drafts: BTreeMap<WorkTabId, String>,
    pub(crate) submitted_query: String,
    pub(crate) active_facet: String,
    pub(crate) rows_by_tab: BTreeMap<WorkTabId, Vec<WorkItemRow>>,
    pub(crate) tm: TaskmarketUiState,
    pub(crate) selected_item_id: Option<String>,
    pub(crate) proposal_drawer: Option<WorkProposalDrawer>,
    pub(crate) visa_active_tempo_tasks: BTreeSet<String>,
    pub(crate) darkbloom: DarkbloomState,
    pub(crate) live_dots: WorkLiveDots,
    pub(crate) antseed_nav_by_project: BTreeMap<String, AntseedProjectNav>,
    pub(crate) arkhai: ArkhaiUiState,
    pub(crate) local: LocalPanelsState,
    pub(crate) taskmarket_via_tor: bool,
    pub(crate) notices: WorkNotices,
    pub(crate) refresh_busy: bool,
    pub(crate) fetch_token: AsyncToken,
    in_flight_abort: AbortSlot,
    last_posture: WorkPosture,
    pub(crate) pending_sync_search: Option<String>,
    pub(crate) scroll_handle: VirtualListScrollHandle,
    pub(crate) search_input: Option<Entity<InputState>>,
    pub(crate) mounted_window_id: Option<WindowId>,
    pub(crate) _subscriptions: Vec<Subscription>,
}

impl Drop for WorkWorkbenchView {
    fn drop(&mut self) {
        self.local.poidh_slot.cancel();
        self.tm.aux.cancel();
        self.tm.wb.cancel();
        self.darkbloom.cancel_in_flight();
        self.local.antseed_cockpit.cancel_in_flight();
        self.local.bio_slot.cancel();
        self.local.bio_viewer.clear_and_cancel();
    }
}

fn read_json_or_default<T: DeserializeOwned + Default>(
    dir: &Path,
    relative: &str,
    mb: u64,
) -> Result<T, String> {
    read_bounded_json(&dir.join(relative), mb * 1024 * 1024)
        .map_err(|e| format!("{relative}: {e}"))
        .map(Option::unwrap_or_default)
}

fn check_non_symlink_file(dir: &Path, relative: &str) -> Result<bool, String> {
    let path = dir.join(relative);
    if std::fs::symlink_metadata(&path).is_err() {
        return Ok(false);
    }
    reject_symlink_path(&path).map_err(|e| format!("{relative}: {e}"))?;
    Ok(std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()))
}

fn parse_tasks_val(val: &Value, src: &str) -> Vec<WorkItemRow> {
    let tasks: Vec<RichTaskSummary> = val
        .get("tasks")
        .and_then(|tasks| serde::Deserialize::deserialize(tasks).ok())
        .unwrap_or_default();
    tasks
        .iter()
        .map(|s| WorkItemRow::from_taskmarket_summary(s, "", src))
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

pub(super) fn is_hex_id(id: &str) -> bool {
    id.len() == 66
        && (id.starts_with("0x") || id.starts_with("0X"))
        && id[2..].bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn task_url(base: &str, id: &str) -> String {
    let origin = TASKMARKET_NETWORKS.iter().find(|n| n.api_base_url == base);
    format!("{}/tasks/{id}", origin.map_or("", |n| n.web_origin))
}

fn tm_read_adapter(
    ctrl: &TaskmarketController,
    link_base: Option<&str>,
) -> Result<Box<dyn TaskmarketAdapter>, String> {
    let Some(base) = link_base else {
        return ctrl.build_adapter(0).map_err(|e| e.to_string());
    };
    let cfg = &ctrl.config;
    let adapter = DirectApiAdapter::new_with_unix(
        base,
        cfg.security_profile,
        cfg.tor_socks_port,
        cfg.tor_socks_unix_path.as_deref(),
        cfg.require_tor,
    )
    .map_err(|e| e.to_string())?;
    Ok(Box::new(adapter))
}

async fn fetch_tm_detail(
    ctrl: &TaskmarketController,
    id: &str,
    link: Option<(&str, &str)>,
) -> Result<(WorkItemRow, RichTaskDetail), String> {
    // The shared dispatcher persists its event-feed snapshot. This view only needs a read.
    let norm_id = if is_hex_id(id) {
        id.to_ascii_lowercase()
    } else {
        id.to_owned()
    };
    let base = link.map(|(_, base)| base);
    let raw = tm_read_adapter(ctrl, base)?
        .get_task(&norm_id, ctrl.resolve_read_auth(None).as_ref())
        .await
        .map_err(|e| e.to_string())?;
    if raw.is_null() {
        return Err(format!("Task not found on Taskmarket for {id}."));
    }
    let mut detail = parse_rich_task_detail_with_context(
        &raw,
        chrono::Utc::now(),
        ctrl.event_feed.unlocked_private_task_ids.contains(&norm_id),
        ctrl.local_tap_state().0,
    );
    if is_hex_id(&detail.summary.id) {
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
    let row = WorkItemRow::from_taskmarket_detail(&detail, base.unwrap_or("Taskmarket Detail"));
    Ok((row, detail))
}

async fn resolve_tm_lookup(
    ctrl: &TaskmarketController,
    lookup: &TaskLookup,
) -> Result<(WorkItemRow, RichTaskDetail), String> {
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
            let raw = tm_read_adapter(ctrl, *link_base)?
                .list_tasks(&filter, ctrl.resolve_read_auth(None).as_ref())
                .await
                .map_err(|e| e.to_string())?;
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
            let id = validate_taskmarket_path_id("taskId", id).map_err(|e| e.to_string())?;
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
                row = WorkItemRow::from_taskmarket_detail(
                    &detail,
                    link_base.unwrap_or("Taskmarket Detail"),
                );
            }
            Ok((row, detail))
        }
    }
}

async fn fetch_tm_browse(
    ctrl: &mut TaskmarketController,
    dir: &Path,
    q: &str,
) -> Result<Vec<WorkItemRow>, String> {
    let mut f = json!({ "limit": 50 });
    if !q.trim().is_empty() {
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

async fn execute_taskmarket_op(
    op: TaskmarketFetchOp,
    dir: PathBuf,
    profile: SecurityProfile,
    tor_port: Option<u16>,
    tor_unix: Option<String>,
    require_tor: bool,
) -> TaskmarketFetchOutcome {
    let mut ctrl = match TaskmarketController::open_readonly(dir.clone()) {
        Ok(c) => c,
        Err(e) => return TaskmarketFetchOutcome::err(format!("Taskmarket unavailable: {e}")),
    };
    ctrl.config.security_profile = profile;
    ctrl.config.require_tor = require_tor;
    ctrl.config.tor_socks_port = tor_port;
    ctrl.config.tor_socks_unix_path = tor_unix;
    let refresh = matches!(op, TaskmarketFetchOp::RefreshAll(_));
    let load_highlighted = refresh || matches!(op, TaskmarketFetchOp::HighlightedOnly);
    let mut out = TaskmarketFetchOutcome::default();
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
                        && !(is_hex_id(&task_id) && r.id.eq_ignore_ascii_case(&task_id)) =>
                {
                    TaskmarketFetchOutcome::err(format!(
                        "Task detail mismatch: expected {task_id}, received {}.",
                        r.id
                    ))
                }
                Ok((r, _)) if expected_chain_id.is_some_and(|exp| r.chain_id != Some(exp)) => {
                    let exp = expected_chain_id.unwrap_or(0);
                    let got = r
                        .chain_id
                        .map_or_else(|| "none".into(), |c| format!("chain {c}"));
                    TaskmarketFetchOutcome::err(format!(
                        "Task network mismatch for {task_id}: expected chain {exp}, received {got}.",
                    ))
                }
                Ok((row, raw)) => TaskmarketFetchOutcome::detail(row, raw, false),
                Err(e) => TaskmarketFetchOutcome::err(format!(
                    "Could not load full task brief for {task_id}: {e}"
                )),
            };
        }
        TaskmarketFetchOp::Search(query) | TaskmarketFetchOp::RefreshAll(query) => {
            let lookup = extract_task_lookup(&query);
            let result = if let Some(lookup) = &lookup {
                resolve_tm_lookup(&ctrl, lookup)
                    .await
                    .map(|(row, raw)| TaskmarketFetchOutcome::detail(row, raw, true))
            } else {
                fetch_tm_browse(&mut ctrl, &dir, &query)
                    .await
                    .map(|rows| TaskmarketFetchOutcome {
                        rows: Some(rows),
                        ..Default::default()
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
                TaskmarketFetchOutcome::err(format!("{action}: {e}"))
            });
            if let Some(rows) = &out.rows
                && lookup.is_none()
            {
                let n = human_plural(rows.len(), "task", "tasks");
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
            let rows = parse_tasks_val(&val, "Highlighted Taskmarket");
            if !refresh {
                out.notice = Some(format!(
                    "Loaded {} highlighted Taskmarket listing(s).",
                    rows.len()
                ));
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

fn verify_arkhai_live_pin(deal: &AlkahestDeal, lbl: &str) -> Result<(), String> {
    let addr = deal
        .escrow_contract
        .as_deref()
        .or_else(|| deal.network.escrow_contract())
        .unwrap_or("");
    verify_arkhai_contract(deal.network.chain_id(), addr, true)
        .map(|_| ())
        .map_err(|e| format!("{lbl} contract pin check refused: {e}"))
}

fn deadline_passed(raw: &str, now: chrono::DateTime<chrono::Utc>) -> Option<bool> {
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dl| now >= dl.with_timezone(&chrono::Utc))
}

fn preview_tempo_tasks(mode: BreakUiMode) -> BTreeSet<String> {
    match mode {
        BreakUiMode::One | BreakUiMode::WorstCase | BreakUiMode::Huge => {
            BTreeSet::from(["tm-tempo-4217-01".into()])
        }
        _ => BTreeSet::new(),
    }
}

impl WorkWorkbenchView {
    pub fn new(
        workspace: Entity<WorkspaceWindow>,
        window_id: String,
        service: DesktopService,
        session: Entity<AppSession>,
        host_readonly: Entity<HostReadOnlyStore>,
        initial_visible: bool,
        cx: &mut Cx,
    ) -> Self {
        let init_sess = session.read(cx).clone();
        let init_mode = cloak_ui_kit::break_ui_mode_for(&window_id, cx);
        let rows_by_tab = WorkTabId::ALL
            .iter()
            .map(|&t| (t, build_work_rows(t, init_mode)))
            .collect();
        let ws_id = workspace.entity_id();
        let s1 = cx.observe(&session, |this, s, cx| {
            let snap = s.read(cx).clone();
            this.on_session_changed(&snap, cx);
        });
        let s2 = cx.observe(&host_readonly, |this, _, cx| {
            this.sync_deep_link(cx);
            cx.notify();
        });
        let s3 = cx.observe(&workspace, |this, w, cx| {
            let ws = w.read(cx);
            let vis = ws.active_sphere == CloakSphere::Work && !ws.help_open;
            let snap = this.session.read(cx).clone();
            this.on_visibility_changed(vis, &snap, cx);
            if vis && this.active_tab == WorkTabId::Darkbloom {
                cx.notify();
            }
        });
        let local_ui = local_ui_entity(&window_id, cx);
        let benchmark = |ui: &LocalUiState| {
            ui.active_benchmark
                .as_ref()
                .map(|bench| format!("{} on {}", bench.suite.id(), bench.endpoint))
        };
        let init_bench = benchmark(local_ui.read(cx));
        let s4 = cx.observe(&local_ui, move |this, ui, cx| {
            this.darkbloom.active_local_benchmark = benchmark(ui.read(cx));
            if this.is_visible && this.active_tab == WorkTabId::Darkbloom {
                cx.notify();
            }
        });
        let settings = service
            .db_path()
            .parent()
            .map(DarkbloomUiSettings::load_readonly)
            .unwrap_or_default();
        let mut view = Self {
            workspace: workspace.downgrade(),
            workspace_entity_id: ws_id,
            window_id,
            service,
            session,
            host_readonly,
            active_tab: WorkTabId::Overview,
            is_visible: initial_visible,
            filter_query: String::new(),
            search_drafts: BTreeMap::new(),
            submitted_query: String::new(),
            active_facet: "All".into(),
            rows_by_tab,
            tm: TaskmarketUiState::default(),
            selected_item_id: None,
            proposal_drawer: None,
            visa_active_tempo_tasks: preview_tempo_tasks(init_mode),
            darkbloom: DarkbloomState::from_loaded_settings(settings, init_bench),
            live_dots: WorkLiveDots::default(),
            antseed_nav_by_project: BTreeMap::new(),
            arkhai: ArkhaiUiState::default(),
            local: LocalPanelsState::default(),
            taskmarket_via_tor: false,
            notices: WorkNotices::default(),
            refresh_busy: false,
            fetch_token: AsyncToken {
                generation: 1,
                revision: 1,
            },
            in_flight_abort: AbortSlot::default(),
            last_posture: WorkPosture::from_session(&init_sess),
            pending_sync_search: None,
            scroll_handle: VirtualListScrollHandle::new(),
            search_input: None,
            mounted_window_id: None,
            _subscriptions: vec![s1, s2, s3, s4],
        };
        if !init_sess.locked && init_mode != BreakUiMode::Normal {
            view.local.bio_viewer.on_break_ui_change(init_mode);
        }
        view.sync_deep_link(cx);
        view
    }

    pub(crate) fn succeed(&mut self, msg: impl Into<String>, cx: &mut Cx) {
        self.notices.succeed(msg);
        cx.notify();
    }
    pub(crate) fn fail(&mut self, msg: impl Into<String>, cx: &mut Cx) {
        self.notices.fail(msg);
        cx.notify();
    }
    pub(crate) fn snapshot_or_fail(&mut self, cx: &mut Cx) -> Option<ServiceSnapshot> {
        self.service
            .snapshot()
            .map_err(|e| self.fail(format!("DesktopService snapshot failed: {e}"), cx))
            .ok()
    }
    fn visible_snapshot(&mut self, cx: &mut Cx) -> Option<ServiceSnapshot> {
        self.is_visible.then(|| self.snapshot_or_fail(cx))?
    }

    fn unlocked_visible_snap(&mut self, msg: &str, cx: &mut Cx) -> Option<ServiceSnapshot> {
        self.is_visible.then(|| self.unlocked_snapshot(msg, cx))?
    }

    pub(super) fn unlocked_snapshot(&mut self, msg: &str, cx: &mut Cx) -> Option<ServiceSnapshot> {
        let snap = self.snapshot_or_fail(cx)?;
        if snap.locked {
            self.fail(msg, cx);
            return None;
        }
        Some(snap)
    }
    pub(super) fn unlocked_data_dir(&mut self, msg: &str, cx: &mut Cx) -> Option<PathBuf> {
        if self.session.read(cx).locked {
            self.fail(msg, cx);
            return None;
        }
        self.data_dir().or_else(|| {
            self.fail("Profile data directory is unavailable.", cx);
            None
        })
    }

    fn proposal_journal(&mut self, cx: &mut Cx) -> Option<ArkhaiJournal> {
        let dir = self.data_dir().or_else(|| {
            self.fail("Profile data directory is unavailable.", cx);
            None
        })?;
        ArkhaiJournal::open(&dir)
            .map_err(|_| self.fail("Could not open Arkhai journal.", cx))
            .ok()
    }

    fn arkhai_posture_sess(s: &AppSession) -> cloak_core::arkhai::ArkhaiNetworkPosture {
        evaluate_arkhai_network_posture(
            s.security_profile,
            s.offline_session_enforced,
            s.tor_available,
        )
    }
    fn imd_policy(&self, s: &AppSession) -> ImdPolicyInput {
        ImdPolicyInput {
            security_profile: s.security_profile,
            offline_session_enforced: s.offline_session_enforced,
            via_tor: self.local.imd_via_tor,
            tor_socks_proxy: self.live_tor_proxy_uri(s.tor_available),
        }
    }

    fn run_local_load<T>(
        &mut self,
        tab: WorkTabId,
        err_pfx: &str,
        build: impl FnOnce(&Path, &Path) -> LoadResult<T>,
        assign: impl FnOnce(&mut Self, LiveLoadState<T>),
        cx: &mut Cx,
    ) {
        let res = self
            .data_dir()
            .ok_or_else(|| "Profile data directory is unavailable.".to_owned())
            .and_then(|dir| {
                let home = self.user_home_dir(&dir);
                build(&dir, &home)
            });
        let loaded = |view: &mut Self, cx: &mut Cx| view.sync_tab_rows(tab, cx);
        let finish = Self::load_completion(err_pfx, assign, loaded);
        finish(self, res, cx);
    }

    fn load_completion<T>(
        failure: &str,
        assign: impl FnOnce(&mut Self, LiveLoadState<T>),
        on_loaded: impl FnOnce(&mut Self, &mut Cx),
    ) -> impl FnOnce(&mut Self, LoadResult<T>, &mut Cx) {
        move |view, result, cx| match result {
            Ok((value, notice)) => {
                assign(view, LiveLoadState::Loaded(value));
                on_loaded(view, cx);
                view.succeed(notice, cx);
            }
            Err(reason) => {
                let message = format!("{failure}: {reason}");
                assign(view, LiveLoadState::Error { reason });
                view.fail(message, cx);
            }
        }
    }

    fn mutate_arkhai_journal<R, E: std::fmt::Display>(
        &mut self,
        lk: &str,
        err_pfx: &str,
        f: impl FnOnce(&ArkhaiJournal) -> Result<R, E>,
        ok_msg: impl FnOnce(R) -> Option<String>,
        cx: &mut Cx,
    ) {
        let Some(dir) = self.unlocked_data_dir(lk, cx) else {
            return;
        };
        let res = ArkhaiJournal::open(&dir)
            .map_err(|e| e.to_string())
            .and_then(|j| f(&j).map_err(|e| e.to_string()));
        match res {
            Ok(v) => {
                self.load_arkhai_snapshot(cx);
                if let Some(m) = ok_msg(v) {
                    self.succeed(m, cx);
                }
            }
            Err(e) => self.fail(format!("{err_pfx}: {e}"), cx),
        }
    }

    fn sync_pearl_cloud(&self, dir: &Path, cx: &mut Cx) {
        let _ = self.workspace.update(cx, |ws, cx| {
            ws.update_cloud_ui(cx, |ui| ui.hydrate_pearl_from_disk(dir));
        });
    }

    pub(super) fn mutate_pearl_and_reload(
        &mut self,
        lk: &str,
        err_pfx: &str,
        f: impl FnOnce(&Path) -> Result<String, PearlError>,
        cx: &mut Cx,
    ) {
        let Some(dir) = self.unlocked_data_dir(lk, cx) else {
            return;
        };
        match f(&dir) {
            Ok(m) => {
                self.sync_pearl_cloud(&dir, cx);
                self.load_pearl_state(cx);
                self.succeed(m, cx);
            }
            Err(e) => self.fail(format!("{err_pfx}: {e}"), cx),
        }
    }

    pub(super) fn mutate_pearl_profile_and_sync(
        &mut self,
        lk: &str,
        err_pfx: &str,
        f: impl FnOnce(&mut PearlConnectionProfile) -> String,
        cx: &mut Cx,
    ) -> bool {
        let Some(dir) = self.unlocked_data_dir(lk, cx) else {
            return false;
        };
        let seed = self.service.door_route_settings();
        match mutate_pearl_state(&dir, |state| {
            let profile = &mut state.profile;
            if pearl_state_path(&dir).symlink_metadata().is_err() {
                profile.residency = seed.pearl_residency;
                profile.custom_base_url = seed.pearl_custom_base_url;
                profile.via_tor = seed.pearl_tor;
            }
            let msg = f(profile);
            Ok((
                msg,
                profile.residency,
                profile.custom_base_url.clone(),
                profile.via_tor,
            ))
        }) {
            Ok((msg, res, custom, tor)) => {
                if self.local.pearl.loaded().is_some_and(|ro| {
                    let p = &ro.persisted.profile;
                    (p.residency, &p.custom_base_url, p.via_tor) != (res, &custom, tor)
                }) {
                    self.local.pearl_wb.cancel_in_flight();
                }
                self.service.sync_pearl_profile(res, custom, tor);
                self.sync_pearl_cloud(&dir, cx);
                self.load_pearl_state(cx);
                self.succeed(msg, cx);
                true
            }
            Err(e) => {
                self.fail(format!("{err_pfx}: {e}"), cx);
                false
            }
        }
    }

    /// Reads an actually live managed Tor SOCKS port or Unix socket path — NEVER hardcodes `9050`.
    pub(crate) fn live_managed_tor_endpoint(&self) -> (Option<u16>, Option<String>) {
        let Some(uri) = self.service.discover_managed_tor_endpoint(true) else {
            return (None, None);
        };
        if let Some(p) = uri
            .strip_prefix("socks5h://127.0.0.1:")
            .or_else(|| uri.strip_prefix("socks5://127.0.0.1:"))
            .and_then(|s| s.parse::<u16>().ok())
        {
            (Some(p), None)
        } else {
            (None, Some(uri))
        }
    }

    pub(crate) fn live_tor_proxy_uri(&self, tor_ok: bool) -> Option<String> {
        self.service.discover_managed_tor_endpoint(tor_ok)
    }

    pub(crate) fn data_dir(&self) -> Option<PathBuf> {
        self.service.db_path().parent().map(Path::to_path_buf)
    }
    pub(crate) fn user_home_dir(&self, fb: &Path) -> PathBuf {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| fb.to_path_buf())
    }

    pub(crate) fn break_ui_mode(&self, cx: &App) -> BreakUiMode {
        cloak_ui_kit::break_ui_mode_for(&self.window_id, cx)
    }

    pub fn apply_sub_route(&mut self, sub: Option<&str>, item_id: Option<&str>, cx: &App) {
        let target = sub.map(WorkTabId::from_slug).unwrap_or(self.active_tab);
        let previous = self.active_tab;
        let changed = previous != target;
        if changed && previous == WorkTabId::Pearl {
            self.local.pearl_wb.cancel_in_flight();
        }
        if changed && previous == WorkTabId::Taskmarket {
            self.tm.last_selected_id = self.selected_item_id.clone();
            self.tm.cancel_aux();
        }
        self.invalidate_in_flight();
        self.live_dots.cancel();
        self.active_tab = target;
        let mut tm_deep_lookup: Option<String> = None;
        if let Some(id) = item_id.filter(|s| !s.is_empty()) {
            self.selected_item_id = Some(id.to_owned());
            if target == WorkTabId::Taskmarket {
                self.tm.last_selected_id = Some(id.to_owned());
                if let Ok(op_id) = uuid::Uuid::parse_str(id) {
                    self.tm.wb.focused_op_id = Some(op_id);
                } else if let Some(lookup) = extract_task_lookup(id) {
                    tm_deep_lookup = Some(lookup.canonical_input());
                }
            }
        } else if changed {
            self.selected_item_id = (target == WorkTabId::Taskmarket)
                .then(|| self.tm.last_selected_id.clone())
                .flatten();
        }
        if changed {
            self.active_facet = "All".into();
            self.search_drafts
                .insert(previous, std::mem::take(&mut self.filter_query));
            let default_query = match target {
                WorkTabId::Taskmarket => {
                    self.sync_tab_rows(WorkTabId::Taskmarket, cx);
                    self.submitted_query.clone()
                }
                WorkTabId::Antseed => self.antseed_nav().network_query,
                _ => String::new(),
            };
            let q = self.search_drafts.remove(&target).unwrap_or(default_query);
            self.filter_query = q.clone();
            self.pending_sync_search = Some(q);
            self.notices.clear();
            self.tm.pending_detail_retry = None;
            self.arkhai.confirming_clear_deals = false;
            self.darkbloom.clear_pending_confirmations();
            self.reset_scroll();
        }
        if let Some(canon) = tm_deep_lookup {
            self.filter_query = canon.clone();
            self.pending_sync_search = Some(canon.clone());
            self.tm.pending_lookup_query = Some(canon);
        }
        if target == WorkTabId::Darkbloom {
            self.darkbloom.auto_refresh_done = false;
        }
        self.proposal_drawer = None;
    }

    pub(crate) fn sync_deep_link(&mut self, cx: &mut Cx) -> bool {
        let is_w = |d: &CloakDestination| matches!(d, CloakDestination::Work { .. });
        let Some(CloakDestination::Work { sub, item_id }) =
            crate::router::consume_destination_for_window(&self.window_id, cx, is_w)
        else {
            return false;
        };
        self.apply_sub_route(Some(sub.canonical_slug()), item_id.as_deref(), cx);
        self.refresh_after_navigation(cx);
        true
    }

    pub(crate) fn refresh_after_navigation(&mut self, cx: &mut Cx) {
        if self.active_tab == WorkTabId::Taskmarket {
            self.refresh_taskmarket_tools(false, cx);
            self.refresh_taskmarket_workbench(true, cx);
            if let Some(pending) = self.tm.pending_lookup_query.clone()
                && !self.refresh_busy
            {
                self.run_taskmarket_lookup_or_queue(pending, cx);
            }
        }
        self.maybe_auto_refresh_darkbloom_from_session(cx);
        let session = self.session.read(cx).clone();
        self.refresh_live_daemon_dots(&session, true, false, cx);
        if self.active_tab == WorkTabId::Overview {
            self.refresh_overview_heatmap_async(&session, true, cx);
        } else if self.active_tab == WorkTabId::Antseed {
            self.refresh_antseed_cockpit_async(&session, true, cx);
        }
    }

    fn select_taskmarket_id(&mut self, id: String) {
        self.selected_item_id = Some(id.clone());
        self.tm.last_selected_id = Some(id);
    }

    pub(crate) fn select_row_id(&mut self, id: String, cx: &mut Cx) {
        if self.active_tab == WorkTabId::Taskmarket {
            if self.refresh_busy {
                self.invalidate_in_flight();
            }
            self.select_taskmarket_id(id);
        } else {
            self.selected_item_id = Some(id);
        }
        cx.notify();
    }
    pub(crate) fn reset_scroll(&self) {
        self.scroll_handle.set_offset(point(px(0.), px(0.)));
    }

    fn search_placeholder(&self) -> SharedString {
        if self.active_tab == WorkTabId::Taskmarket {
            "Search tasks or paste link / TSK-… ID".into()
        } else {
            format!("Search {}…", self.active_tab.spec().filter_hint).into()
        }
    }

    fn sync_search_input(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(input) = &self.search_input
            && let Some(value) = self.pending_sync_search.take()
        {
            if self.active_tab == WorkTabId::Taskmarket {
                self.tm.last_auto_lookup = extract_task_lookup(&value).map(|l| l.canonical_input());
            }
            input.update(cx, |state, cx| {
                state.set_placeholder(self.search_placeholder(), w, cx);
                state.set_value(value, w, cx);
            });
        }
    }

    pub(crate) fn ensure_mounted(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.active_tab == WorkTabId::Pearl && !self.session.read(cx).locked {
            self.mount_pearl_inputs(w, cx);
        }
        if self.active_tab == WorkTabId::Taskmarket {
            self.ensure_taskmarket_inputs(w, cx);
            if !self.tm.tools_loaded {
                self.refresh_taskmarket_tools(false, cx);
            }
            if !self.tm.wb.snapshot_loaded {
                self.refresh_taskmarket_workbench(false, cx);
            }
        }
        if self.search_input.is_none() {
            let ph = self.search_placeholder();
            let inp = cx.new(|cx| capped_input(w, cx, ph, 2048));
            let sub = cx.subscribe_in(&inp, w, |this, state, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => {
                    let val = state.read(cx).value().to_string();
                    let prev = std::mem::replace(&mut this.filter_query, val.clone());
                    if this.active_tab == WorkTabId::Taskmarket {
                        if val.trim().is_empty() {
                            this.tm.last_auto_lookup = None;
                            this.tm.pending_lookup_query = None;
                        } else if val.len() >= prev.len().saturating_add(8)
                            && this.break_ui_mode(cx) == BreakUiMode::Normal
                            && let Some(lookup) = extract_task_lookup(&val)
                        {
                            let canon = lookup.canonical_input();
                            if this.tm.last_auto_lookup.as_deref() != Some(canon.as_str())
                                && !this.refresh_busy
                            {
                                this.tm.last_auto_lookup = Some(canon.clone());
                                this.tm.pending_lookup_query = None;
                                this.run_taskmarket_lookup_or_queue(canon, cx);
                            }
                        }
                    } else if this.active_tab == WorkTabId::Antseed
                        && this.antseed_nav().active_sub_tab == AntseedSubTab::Network
                    {
                        this.antseed_nav_mut().network_query = val;
                    }
                    this.reset_scroll();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } if this.active_tab == WorkTabId::Taskmarket => {
                    this.submit_taskmarket_search(cx);
                }
                _ => {}
            });
            self.search_input = Some(inp);
            self._subscriptions.push(sub);
        }
        self.sync_search_input(w, cx);
        if self.mounted_window_id.is_none() {
            let (win_id, ws_id) = (w.window_handle().window_id(), self.workspace_entity_id);
            self.mounted_window_id = Some(win_id);
            self._subscriptions.push(cx.on_window_closed(move |cx, id| {
                if id == win_id {
                    super::remove_work_view(ws_id, cx);
                }
            }));
        }
    }

    pub(crate) fn invalidate_in_flight(&mut self) -> AsyncToken {
        self.darkbloom.cancel_in_flight();
        self.in_flight_abort.cancel();
        self.fetch_token.generation = self.fetch_token.generation.saturating_add(1);
        self.fetch_token.revision = self.fetch_token.revision.saturating_add(1);
        self.refresh_busy = false;
        if self
            .notices
            .notice
            .as_deref()
            .is_some_and(|s| s.starts_with("Loading "))
        {
            self.notices.notice = None;
        }
        self.fetch_token
    }

    pub(crate) fn on_visibility_changed(&mut self, vis: bool, s: &AppSession, cx: &mut Cx) {
        if self.is_visible == vis {
            return;
        }
        self.is_visible = vis;
        if !vis {
            self.local.poidh_slot.cancel();
            self.live_dots.cancel();
            self.tm.cancel_aux();
            self.invalidate_in_flight();
            self.darkbloom.clear_pending_confirmations();
            self.local.antseed_cockpit.cancel_in_flight();
            self.local.pearl_wb.cancel_in_flight();
            self.local.bio_slot.cancel();
            self.local.bio_viewer.cancel_in_flight();
        } else {
            self.sync_deep_link(cx);
            self.on_session_changed(s, cx);
            self.refresh_live_daemon_dots(s, true, false, cx);
            if self.active_tab == WorkTabId::Pearl
                && !s.locked
                && self.local.pearl.loaded().is_some()
            {
                self.load_pearl_state(cx);
            } else if self.active_tab == WorkTabId::Darkbloom {
                self.darkbloom.auto_refresh_done = false;
                self.maybe_auto_refresh_darkbloom(s, cx);
            } else if self.active_tab == WorkTabId::Overview {
                self.refresh_overview_heatmap_async(s, true, cx);
            } else if self.active_tab == WorkTabId::Antseed {
                self.refresh_antseed_cockpit_async(s, true, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn sync_session_posture(&mut self, s: &AppSession, cx: &App) -> bool {
        let lp = self.last_posture;
        let down = s.offline_session_enforced
            || s.security_profile != SecurityProfile::PrivateCloud
            || s.locked;
        let p_chg = s.security_profile != lp.profile
            || s.offline_session_enforced != lp.offline
            || s.tor_available != lp.tor_available;
        let posture = WorkPosture::from_session(s);
        let drift = posture != lp;
        if !drift
            && !(s.locked
                && (self.proposal_drawer.is_some() || self.local.bio_viewer.has_active_data()))
        {
            return false;
        }
        if down || drift {
            self.local.poidh_slot.cancel();
            self.invalidate_in_flight();
            self.tm.cancel_aux();
            self.darkbloom.on_posture_change(s, down, drift);
            if down {
                self.local.pearl_wb.on_posture_down(s.locked);
            } else {
                self.local.pearl_wb.cancel_in_flight();
            }
            if s.locked || s.service_generation != lp.service_generation {
                self.clear_bio_workspace(cx);
                self.local.bio_viewer.on_lock();
            }
            if s.service_generation != lp.service_generation {
                self.local.poidh = LiveLoadState::NotLoaded;
                self.local.poidh_feed = LiveLoadState::NotLoaded;
                self.local.poidh_note = None;
                self.tm.wb.clear_on_lock();
            }
            if s.locked {
                self.live_dots.clear();
                self.tm.active_handoff = None;
                self.tm.detected_tools.clear();
                self.tm.tools_loaded = false;
                self.tm.tap_ready = false;
                self.tm.tap_pending = false;
                self.tm.resolved_details_raw.clear();
                self.tm.pending_lookup_query = None;
                self.tm.last_auto_lookup = None;
                self.tm.pending_detail_retry = None;
                self.tm.wb.clear_on_lock();
            } else {
                self.live_dots.cancel();
                if down {
                    self.live_dots.darkbloom_running = false;
                }
                self.live_dots.checked_at = None;
            }
            self.sync_tab_rows(WorkTabId::Darkbloom, cx);
            self.local.antseed_market_note = None;
            self.local.antseed_verifier_note = None;
            self.local.antseed_confirming_repair = None;
            if down {
                self.live_dots.antseed_running = false;
                self.local.antseed_cockpit.on_posture_down(s.locked);
                self.arkhai.orderbook = LiveLoadState::NotLoaded;
                clear_live_orderbook_cache();
                self.arkhai.confirming_clear_deals = false;
                self.arkhai.route = None;
                self.local.poidh_feed = LiveLoadState::NotLoaded;
                self.local.imd_live = LiveLoadState::NotLoaded;
                if s.locked {
                    self.local.poidh = LiveLoadState::NotLoaded;
                    self.local.poidh_note = None;
                    self.proposal_drawer = None;
                }
            } else if p_chg {
                self.arkhai.route = None;
            }
            let now = chrono::Utc::now();
            if let LiveLoadState::Loaded(snap) = &mut self.arkhai.snapshot {
                let pos = Self::arkhai_posture_sess(s);
                let exp = snap.deals.iter().any(|d| {
                    let live_ok = !d.live_broadcast
                        || d.broadcast_status.as_deref() == Some("confirmed")
                        || d.escrow_uid.is_some();
                    let st_ok = matches!(
                        d.stage,
                        AlkahestStage::EscrowLocked | AlkahestStage::ArbiterCheck
                    );
                    live_ok
                        && st_ok
                        && deadline_passed(&d.terms.reclaim_deadline_utc, now) == Some(true)
                });
                if !exp
                    && let Some(dir) = self.service.db_path().parent()
                    && let Ok(fresh) =
                        ArkhaiJournal::open(dir).and_then(|j| j.snapshot_readonly(pos.clone(), now))
                {
                    *snap = fresh;
                } else {
                    snap.posture = pos;
                }
            }
            let pol = self.imd_policy(s);
            if let LiveLoadState::Loaded(imd) = &mut self.local.imd {
                imd.capabilities = pol.to_network_policy().capabilities(None, &[]);
            }
            if let LiveLoadState::Loaded(m) = &mut self.local.malibu {
                let eg = evaluate_egress_policy(
                    s.security_profile,
                    s.offline_session_enforced,
                    false,
                    false,
                    EgressTransport::DirectPrivateCloudOnly,
                );
                m.egress_allowed = eg.allowed;
                m.egress_reason = eg.reason;
            }
            let mut pearl_refreshed = false;
            if let LiveLoadState::Loaded(p) = &mut self.local.pearl
                && let Some(dir) = self.service.db_path().parent()
                && let Ok(parsed) = read_bounded_json::<PearlPersistedState>(
                    &pearl_state_path(dir),
                    4 * 1024 * 1024,
                )
            {
                let exists = parsed.is_some();
                let mut persisted = parsed.unwrap_or_default();
                persisted.sync_daily_spend_for_day(now);
                p.state_file_exists = exists;
                p.spend = pearl_spend_for_state(dir, exists, &persisted, now);
                p.has_api_key = !s.locked && has_stored_pearl_api_key(dir);
                p.persisted = persisted;
                self.local
                    .pearl_wb
                    .sync_cap_drafts_if_clean(&p.persisted.profile);
                refresh_pearl_readiness(p, s, dir, now);
                pearl_refreshed = true;
            }
            if pearl_refreshed {
                self.sync_tab_rows(WorkTabId::Pearl, cx);
            }
        }
        if let Some(d) = self.proposal_drawer.as_mut()
            && drift
        {
            d.revalidate(posture, self.fetch_token.revision);
        }
        self.last_posture = posture;
        if down
            || s.policy_epoch != lp.policy_epoch
            || s.service_generation != lp.service_generation
        {
            self.sync_tab_rows(WorkTabId::Poidh, cx);
        }
        true
    }

    pub(crate) fn on_session_changed(&mut self, s: &AppSession, cx: &mut Cx) {
        let changed = self.sync_session_posture(s, cx);
        self.maybe_auto_refresh_darkbloom(s, cx);
        if changed {
            self.refresh_live_daemon_dots(s, false, false, cx);
            cx.notify();
        }
    }

    pub(crate) fn select_tab(&mut self, tab: WorkTabId, w: &mut Window, cx: &mut Cx) {
        if self.active_tab == tab {
            return;
        }
        self.apply_sub_route(Some(tab.slug()), None, cx);
        self.sync_search_input(w, cx);
        self.refresh_after_navigation(cx);
        cx.notify();
    }

    pub(crate) fn on_break_ui_mode_changed(&mut self, mode: BreakUiMode, cx: &mut Cx) {
        self.invalidate_in_flight();
        self.tm.cancel_aux();
        self.darkbloom.clear_pending_confirmations();
        super::yukon::on_yukon_break_ui_changed(&self.window_id, mode, cx);
        self.local.poidh_slot.cancel();
        super::poidh::on_poidh_break_ui_changed(&self.window_id, mode, cx);
        let locked = self.session.read(cx).locked;
        self.clear_bio_workspace(cx);
        if locked {
            self.local.pearl_wb.on_posture_down(true);
            self.local.bio_viewer.on_lock();
        } else {
            self.local.pearl_wb.cancel_in_flight();
            self.local.bio_viewer.on_break_ui_change(mode);
        }
        if mode == BreakUiMode::Normal
            && !locked
            && let Some(dir) = self.data_dir()
        {
            self.darkbloom
                .reset_draft_from_disk(DarkbloomUiSettings::load_readonly(&dir));
        }
        let sess = self.session.read(cx).clone();
        if mode == BreakUiMode::Normal {
            self.refresh_live_daemon_dots(&sess, true, false, cx);
        } else {
            self.live_dots.clear();
        }
        for &tab in WorkTabId::ALL {
            let rows = if mode == BreakUiMode::Normal {
                self.live_rows_for_tab(tab)
            } else {
                build_work_rows(tab, mode)
            };
            self.rows_by_tab.insert(tab, rows);
        }
        self.visa_active_tempo_tasks = preview_tempo_tasks(mode);
        self.selected_item_id = None;
        self.proposal_drawer = None;
        self.reset_scroll();
        let m = format!(
            "BreakUI mode switched to {} (data boundary swap only).",
            mode.label()
        );
        self.succeed(m, cx);
    }

    pub(crate) fn filtered_rows(&self, cx: &App) -> Vec<WorkItemRow> {
        let srv = self.active_tab == WorkTabId::Taskmarket
            && self.break_ui_mode(cx) == BreakUiMode::Normal
            && !self.submitted_query.is_empty()
            && self.filter_query.trim() == self.submitted_query.trim();
        let q = pick(srv, "", self.filter_query.as_str());
        self.rows_by_tab
            .get(&self.active_tab)
            .into_iter()
            .flatten()
            .filter(|r| r.matches_filter(q, &self.active_facet))
            .cloned()
            .collect()
    }
    pub(crate) fn total_tab_row_count(&self) -> usize {
        self.rows_by_tab.get(&self.active_tab).map_or(0, Vec::len)
    }

    pub(crate) fn selected_row(&self, cx: &App) -> Option<WorkItemRow> {
        let id = self.selected_item_id.as_deref()?;
        let rows = self.rows_by_tab.get(&self.active_tab)?;
        let highlighted = if self.active_tab == WorkTabId::Taskmarket {
            self.tm.highlighted_rows.as_slice()
        } else {
            &[]
        };
        let row = rows.iter().chain(highlighted).find(|r| r.id == id)?;
        if row.tab == WorkTabId::Taskmarket && self.break_ui_mode(cx) == BreakUiMode::Normal {
            return Some(
                self.cached_taskmarket_detail(row)
                    .unwrap_or_else(|| row.clone()),
            );
        }
        Some(row.clone())
    }

    pub(crate) fn live_rows_for_tab(&self, tab: WorkTabId) -> Vec<WorkItemRow> {
        use WorkItemRow as Row;
        let mut rows = Vec::new();
        match tab {
            WorkTabId::Darkbloom
                if is_apple_silicon_host(&self.service.platform_capabilities())
                    && self.darkbloom.is_live_connected() =>
            {
                rows.extend(
                    self.darkbloom
                        .telemetry
                        .models
                        .iter()
                        .map(darkbloom_model_to_work_row),
                );
            }
            WorkTabId::Taskmarket => return self.tm.live_rows.clone(),
            WorkTabId::Arkhai => {
                if let Some(snapshot) = self.arkhai.snapshot.loaded() {
                    rows.extend(snapshot.deals.iter().map(Row::from_arkhai_deal));
                    rows.extend(snapshot.proposals.iter().map(Row::from_arkhai_proposal));
                }
            }
            WorkTabId::Bio => {
                if let Some(bio) = self.local.bio.loaded() {
                    rows.extend(bio.notebooks.iter().map(Row::from_bio_notebook));
                    rows.extend(bio.operations.iter().map(Row::from_bio_science_op));
                }
            }
            WorkTabId::Pearl => {
                if let Some(pearl) = self.local.pearl.loaded() {
                    let receipts = &pearl.persisted.recent_receipts;
                    let custom = pearl.persisted.profile.custom_base_url.as_deref();
                    rows.extend(receipts.iter().map(|r| Row::from_pearl_receipt(r, custom)));
                }
            }
            WorkTabId::Poidh => {
                if let Some(local) = self.local.poidh.loaded() {
                    let now = chrono::Utc::now();
                    let live_epoch = Some(self.last_posture.policy_epoch)
                        .filter(|&e| e > 0)
                        .or_else(|| local.wallet.as_ref().and_then(|w| w.live_policy_epoch));
                    rows.extend(
                        local
                            .ops
                            .iter()
                            .map(|op| Row::from_poidh_op(op, now, live_epoch)),
                    );
                    rows.extend(local.drafts.iter().map(Row::from_poidh_draft));
                }
                if let Some(feed) = self.local.poidh_feed.loaded() {
                    rows.extend(feed.items.iter().map(Row::from_poidh_feed_item));
                }
            }
            WorkTabId::Imd => {
                if let Some(imd) = self.local.imd.loaded() {
                    rows.extend(imd.proposals.iter().map(Row::from_imd_proposal));
                    for (key, page) in &imd.cached_pages {
                        rows.push(Row::from_imd_cached(key, page));
                    }
                    for (name, bytes) in &imd.quarantined_items {
                        rows.push(Row::from_imd_quarantined(name, *bytes));
                    }
                }
            }
            WorkTabId::Malibu => {
                if let Some(host) = self.local.malibu.loaded() {
                    rows.extend(host.proposals.iter().map(Row::from_malibu_proposal));
                }
            }
            _ => {}
        }
        rows
    }

    pub(crate) fn sync_tab_rows(&mut self, tab: WorkTabId, cx: &App) {
        if self.break_ui_mode(cx) == BreakUiMode::Normal {
            let rows = self.live_rows_for_tab(tab);
            self.rows_by_tab.insert(tab, rows);
        }
    }

    fn local_load_status(&self, tab: WorkTabId) -> Option<(bool, Option<&str>)> {
        fn st<T>(s: &LiveLoadState<T>) -> (bool, Option<&str>) {
            (s.loaded().is_some(), s.error())
        }
        Some(match tab {
            WorkTabId::Arkhai => st(&self.arkhai.snapshot),
            WorkTabId::Bio => st(&self.local.bio),
            WorkTabId::Pearl => st(&self.local.pearl),
            WorkTabId::Poidh => st(&self.local.poidh),
            WorkTabId::Imd => st(&self.local.imd),
            WorkTabId::Malibu => st(&self.local.malibu),
            _ => return None,
        })
    }

    pub(crate) fn active_tab_empty_copy(&self, has_filter: bool) -> (&'static str, String) {
        let tab = self.active_tab;
        let spec = tab.spec();
        if has_filter {
            let hint = format!("Try clearing filters ({}).", spec.filter_hint);
            return ("No matching records", hint);
        }
        if tab == WorkTabId::Darkbloom {
            let lease = self.live_darkbloom_lease_state();
            let caps = self.service.platform_capabilities();
            return self.darkbloom.empty_copy(&caps, &lease);
        }
        let label = spec.label;
        let items = spec.item_nouns.1;
        match self.local_load_status(tab) {
            Some((_, Some(reason))) => ("Local snapshot error", reason.to_owned()),
            Some((false, None)) => {
                let hint = format!("{label} not inspected yet. Click Load Snapshot or Refresh.");
                ("Snapshot not loaded yet", hint)
            }
            Some((true, None)) => (
                "No local records",
                format!("{label} loaded cleanly with 0 {items}."),
            ),
            None => {
                if tab == WorkTabId::Antseed {
                    return (
                        "Serving Cockpit Ready",
                        "Serve local inference with Antseed Colony above, or browse Network offers when Cloud is allowed.".into(),
                    );
                }
                let detail = if tab == WorkTabId::Taskmarket {
                    "Search or paste taskmarket.dev/tasks/<id> above, or click Refresh when Cloud is allowed.".into()
                } else {
                    format!("No live {items} loaded for this profile yet.")
                };
                ("No live records yet", detail)
            }
        }
    }

    pub(crate) fn pending_reconcile_count(&self, tab: WorkTabId, cx: &App) -> usize {
        if self.break_ui_mode(cx) == BreakUiMode::Normal && tab == WorkTabId::Arkhai {
            return self.arkhai.snapshot.loaded().map_or(0, |s| {
                s.action_graph.in_flight_tx_count
                    + s.reclaimable_deal_count
                    + s.pending_proposal_count
            });
        }
        self.rows_by_tab
            .get(&tab)
            .map_or(0, |rs| rs.iter().filter(|r| r.needs_reconcile).count())
    }

    pub(crate) fn active_blockers(&self, s: &AppSession, cx: &App) -> Vec<ActionBlocker> {
        evaluate_action_graph(ActionGraphInput {
            tab: self.active_tab,
            profile: s.security_profile,
            offline: s.offline_session_enforced,
            tor_available: s.tor_available,
            locked: s.locked,
            caps: self.service.platform_capabilities(),
            pending_reconcile_count: self.pending_reconcile_count(self.active_tab, cx),
            has_tempo_collision: !self.visa_active_tempo_tasks.is_empty(),
            pearl_cap_reached: self.active_tab == WorkTabId::Pearl && self.is_pearl_cap_reached(),
            has_open_proposal: self.proposal_drawer.is_some(),
        })
    }

    pub(crate) fn is_network_allowed(&self, s: &AppSession) -> bool {
        session_cloud_allowed(s)
    }

    pub(crate) fn read_only_pearl_spend(&self) -> Option<(PearlSpendSummary, u64)> {
        self.read_only_pearl_spend_caps().map(|(s, d, _)| (s, d))
    }

    fn read_only_pearl_spend_caps(&self) -> Option<(PearlSpendSummary, u64, u64)> {
        match &self.local.pearl {
            LiveLoadState::Loaded(ro) => {
                return Some((
                    ro.spend.clone(),
                    ro.persisted.profile.daily_spend_cap_micro_usd,
                    ro.persisted.profile.session_spend_cap_micro_usd,
                ));
            }
            LiveLoadState::Error { .. } => return None,
            LiveLoadState::NotLoaded => {}
        }
        let dir = self.data_dir()?;
        let p = read_bounded_json::<PearlPersistedState>(&pearl_state_path(&dir), 4 * 1024 * 1024)
            .ok()??;
        Some((
            pearl_active_spend_summary(&dir, chrono::Utc::now()),
            p.profile.daily_spend_cap_micro_usd,
            p.profile.session_spend_cap_micro_usd,
        ))
    }

    pub(crate) fn is_pearl_cap_reached(&self) -> bool {
        self.read_only_pearl_spend_caps().is_some_and(|(s, d, sc)| {
            (d > 0 && s.effective_today_micro_usd >= d)
                || (sc > 0 && s.session_effective_micro_usd >= sc)
        })
    }

    pub(crate) fn proposal_block_reason(
        &self,
        d: &WorkProposalDrawer,
        s: &AppSession,
    ) -> Option<String> {
        if s.locked {
            return Some("Session locked — approval refused.".into());
        }
        if let Some(sr) = &d.stale_reason {
            return Some(sr.clone());
        }
        if d.outcome_status.is_some() {
            return Some("Preview already staged for this revision.".into());
        }
        if !d.ack_checked {
            return Some("Check the required risk acknowledgment first.".into());
        }
        let is_sim = d.tab == WorkTabId::Arkhai
            && (d.operation_id == "arkhai.approve_agent_proposal.v3"
                || d.clear_sign_lines
                    .iter()
                    .any(|(k, v)| k == "Mode" && v == "Local Simulation"));
        if d.tab.spec().requires_private_cloud_online && !is_sim && !self.is_network_allowed(s) {
            return Some("Network execution blocked by global privacy profile. Switch to Cloud allowed in Settings.".into());
        }
        if d.tab == WorkTabId::Poidh {
            let is_step1 = d.operation_id.contains("shield_step1");
            let op_via_tor = d
                .clear_sign_lines
                .iter()
                .any(|(k, v)| k == "Verified via Tor" && v == "Yes");
            if is_step1 && !s.tor_available {
                return Some("POIDH Step-1 shielded transfer requires active Tor routing; clearnet fallback is blocked.".into());
            }
            if (self.local.poidh_via_tor || op_via_tor) && !s.tor_available {
                return Some("POIDH Tor mode is enabled for this transaction; start Tor or prepare a Direct HTTPS quote.".into());
            }
            if self.local.poidh_slot.is_active() {
                return Some("Wait for the current POIDH operation to finish.".into());
            }
        }
        if d.tab == WorkTabId::Pearl && self.is_pearl_cap_reached() {
            return Some("Pearl durable UTC spend cap reached.".into());
        }
        if d.tab == WorkTabId::Taskmarket
            && let Some(cid) = d.chain_id
        {
            return check_visa_tempo_collision(cid, &d.row_id, &self.visa_active_tempo_tasks);
        }
        None
    }

    pub(crate) fn submit_taskmarket_search(&mut self, cx: &mut Cx) {
        let query = self.filter_query.trim().to_owned();
        if let Some(lookup) = extract_task_lookup(&query) {
            return self.run_taskmarket_lookup_or_queue(lookup.canonical_input(), cx);
        }
        self.tm.pending_lookup_query = None;
        self.run_taskmarket_fetch(TaskmarketFetchOp::Search(query), cx);
    }

    pub(crate) fn run_taskmarket_lookup_or_queue(&mut self, query: String, cx: &mut Cx) {
        self.tm.pending_lookup_query = Some(query.clone());
        self.run_taskmarket_fetch(TaskmarketFetchOp::Search(query), cx);
    }

    pub(super) fn retry_taskmarket_lookup(&mut self, cx: &mut Cx) {
        if let Some(query) = self.tm.pending_lookup_query.clone() {
            self.run_taskmarket_lookup_or_queue(query, cx);
        }
    }

    pub(super) fn use_direct_and_retry_lookup(&mut self, cx: &mut Cx) {
        self.taskmarket_via_tor = false;
        self.retry_taskmarket_lookup(cx);
    }

    pub(super) fn taskmarket_lookup_hint(&self, s: &AppSession) -> (&'static str, bool) {
        if s.locked {
            ("Unlock Cloak, then retry the lookup.", false)
        } else if s.offline_session_enforced {
            ("End the offline session in Settings, then retry.", false)
        } else if !self.is_network_allowed(s) {
            ("Choose Cloud allowed in Settings, then retry.", false)
        } else if self.taskmarket_via_tor
            && (!s.tor_available || self.live_tor_proxy_uri(s.tor_available).is_none())
        {
            ("Start Tor and retry, or use a direct connection.", true)
        } else {
            ("Retry to open the task.", false)
        }
    }

    pub(super) fn dismiss_taskmarket_lookup(&mut self, cx: &mut Cx) {
        self.tm.pending_lookup_query = None;
        self.notices.error = None;
        cx.notify();
    }
    pub(crate) fn load_highlighted_tasks(&mut self, cx: &mut Cx) {
        self.run_taskmarket_fetch(TaskmarketFetchOp::HighlightedOnly, cx);
    }

    pub(crate) fn cache_resolved_taskmarket_detail(&mut self, d: &WorkItemRow, cx: &App) {
        if d.tab != WorkTabId::Taskmarket || !d.has_full_taskmarket_detail() {
            return;
        }
        self.tm
            .resolved_details
            .insert((d.id.clone(), d.chain_id), d.clone());
        let target = task_link_target(&d.identifier);
        let hit = |r: &WorkItemRow| {
            r.id == d.id
                && (r.chain_id == d.chain_id
                    || (r.chain_id.is_none()
                        && (r.identifier == d.identifier
                            || task_link_target(&r.identifier) == target)))
        };
        let replace = |rows: &mut [WorkItemRow]| {
            let mut updated = false;
            for row in rows.iter_mut().filter(|r| hit(r)) {
                *row = d.clone();
                updated = true;
            }
            updated
        };
        if !replace(&mut self.tm.live_rows) {
            self.tm.live_rows.insert(0, d.clone());
        }
        replace(&mut self.tm.highlighted_rows);
        self.sync_tab_rows(WorkTabId::Taskmarket, cx);
    }

    pub(crate) fn cached_taskmarket_detail(&self, r: &WorkItemRow) -> Option<WorkItemRow> {
        if r.has_full_taskmarket_detail() {
            return Some(r.clone());
        }
        if let Some(h) = self.tm.resolved_details.get(&(r.id.clone(), r.chain_id))
            && h.id == r.id
            && h.chain_id == r.chain_id
        {
            return Some(h.clone());
        }
        if r.chain_id.is_none()
            && let Some(tgt) = task_link_target(&r.identifier)
        {
            return self
                .tm
                .resolved_details
                .values()
                .find(|h| h.id == r.id && task_link_target(&h.identifier).as_ref() == Some(&tgt))
                .cloned();
        }
        None
    }

    pub(super) fn launch_selected_taskmarket_draft(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(row) = self.selected_row(cx) {
            self.launch_isolated_taskmarket_draft(&row, w, cx);
        }
    }

    pub(super) fn connect_taskmarket_agent(&self, w: &mut Window, cx: &mut Cx) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| ws.select_sphere(CloakSphere::Apps, w, cx));
        }
    }

    pub(super) fn copy_taskmarket_text(&mut self, text: &str, cx: &mut Cx) {
        if !self.session.read(cx).locked {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
            self.succeed("Copied to the clipboard.", cx);
        }
    }

    fn spawn_taskmarket_aux<T: Send + 'static>(
        &mut self,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        self.tm.cancel_aux();
        self.tm.aux.busy = spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &self.tm.aux.abort,
            |view, cx| view.work_guard(view.tm.aux.gen_id, false, cx),
            move |_| work(),
            move |view, result, cx| {
                view.tm.aux.finish();
                match result.unwrap_or_else(|| Err("background task cancelled".into())) {
                    Ok(value) => apply(view, value, cx),
                    Err(e) => view.fail(format!("Taskmarket agent setup failed: {e}"), cx),
                }
                cx.notify();
            },
        );
    }

    pub(crate) fn refresh_taskmarket_tools(&mut self, force: bool, cx: &mut Cx) {
        if self.tm.aux.busy || (self.tm.tools_loaded && !force) || self.session.read(cx).locked {
            return;
        }
        let Some(dir) = self.data_dir() else { return };
        let home = self.user_home_dir(&dir);
        let door = format!(
            "http://127.0.0.1:{}",
            self.host_readonly.read(cx).host.door_port
        );
        let chain = self.selected_row(cx).and_then(|row| row.chain_id);
        let scan = move || {
            let tools = LocalToolDetector::detect_installed(
                &home,
                &door,
                &format!("{door}/v1"),
                None,
                true,
            );
            let tap = TaskmarketController::open_readonly(dir)
                .ok()
                .map(|mut ctrl| {
                    if let Some(chain) = chain {
                        ctrl.config.chain_id = chain;
                    }
                    ctrl.local_tap_state()
                });
            Ok((tools, tap))
        };
        self.spawn_taskmarket_aux(
            scan,
            move |view, (tools, tap), cx| {
                if view.selected_row(cx).and_then(|row| row.chain_id) == chain {
                    view.tm.update_tap(tap);
                }
                if let Some(h) = &mut view.tm.active_handoff {
                    h.wired = tools
                        .iter()
                        .any(|tool| Some(&tool.id) == h.tool_id.as_ref() && tool.wired);
                }
                view.tm.detected_tools = tools;
                view.tm.tools_loaded = true;
            },
            cx,
        );
    }

    pub(crate) fn assign_taskmarket_to_agent(
        &mut self,
        row: WorkItemRow,
        tool_id: Option<String>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.open_taskmarket_row(row, TaskDetailIntent::AssignAgent(tool_id), w, cx);
    }

    fn prepare_taskmarket_agent_handoff(
        &mut self,
        detail: &WorkItemRow,
        tool_id: Option<String>,
        cx: &mut Cx,
    ) {
        if detail.flagged_untrusted {
            return self.fail(FLAGGED_BRIEF, cx);
        }
        let Some(dir) = self.unlocked_data_dir("Unlock Cloak to prepare a workspace.", cx) else {
            return;
        };
        let Some(rich) = self.tm.raw_detail(detail).cloned() else {
            return self.fail("Reopen this task to load the full brief.", cx);
        };
        let tool = self
            .tm
            .detected_tools
            .iter()
            .find(|t| Some(&t.id) == tool_id.as_ref())
            .cloned();
        if tool_id.is_some() && tool.is_none() {
            return self.fail("Refresh agents and choose an installed agent.", cx);
        }
        let port = self.host_readonly.read(cx).host.door_port;
        let tap_ready = self.tm.tap_ready;
        let requires_tap = detail.public_brief.as_ref().is_some_and(|b| b.requires_tap);
        let service = self.service.clone();
        let prepare = move || {
            if !service.snapshot().is_ok_and(|s| !s.locked) {
                return Err("Unlock Cloak to prepare a workspace.".into());
            }
            let ws = create_isolated_workspace_in(&dir.join("taskmarket"), &rich)
                .map_err(|e| e.to_string())?;
            let plan = tool.as_ref().map(|tool| {
                build_harness_launch_plan(
                    tool,
                    &ws.workspace_path,
                    &ws.prompt_seed,
                    &ws.task_id,
                    port,
                    None,
                )
            });
            let is_gui = plan
                .as_ref()
                .is_some_and(|p| p.mode == HarnessLaunchMode::GuiFolder);
            Ok(TaskmarketAgentHandoff {
                task_id: ws.task_id,
                reference_code: rich.summary.reference_code,
                tool_id,
                tool_name: tool
                    .as_ref()
                    .map_or_else(|| "Personal agent".into(), |t| t.name.clone()),
                workspace_path: ws.workspace_path,
                shell_command: plan.filter(|_| !is_gui).map(|p| p.shell_command),
                prompt_seed: ws.prompt_seed,
                is_gui,
                wired: tool.is_some_and(|t| t.wired),
                requires_tap,
                tap_ready,
                free_submission: rich.summary.submit_requires_payment == Some(false),
                expects_video: brief_expects_video(&rich.description),
            })
        };
        self.spawn_taskmarket_aux(
            prepare,
            |view, handoff, cx| {
                if view.selected_item_id.as_ref() != Some(&handoff.task_id) {
                    return;
                }
                let (text, kind) = match &handoff.shell_command {
                    Some(command) => (command, "command"),
                    None => (&handoff.prompt_seed, "prompt"),
                };
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                let task = handoff
                    .reference_code
                    .as_deref()
                    .unwrap_or(&handoff.task_id);
                let mut msg =
                    format!("Workspace ready for {task}. Copied the {kind} to the clipboard.");
                if handoff.expects_video {
                    msg.push_str(" Review the video before uploading.");
                }
                if handoff.free_submission {
                    msg.push_str(" No submission fee.");
                }
                view.tm.active_handoff = Some(handoff);
                view.succeed(msg, cx);
            },
            cx,
        );
        if self.tm.aux.busy {
            self.succeed("Preparing the isolated workspace…", cx);
        }
    }

    pub(crate) fn open_taskmarket_row(
        &mut self,
        row: WorkItemRow,
        intent: TaskDetailIntent,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let normal = self.break_ui_mode(cx) == BreakUiMode::Normal;
        let launch =
            intent == TaskDetailIntent::IsolatedChat && !self.session.read(cx).locked && normal;
        if row.tab != WorkTabId::Taskmarket || !normal {
            self.select_row_id(row.id.clone(), cx);
            if launch {
                self.launch_isolated_taskmarket_draft_ready(&row, w, cx);
            }
            return;
        }
        self.tm.pending_detail_retry = None;
        if let Some(detail) = self.cached_taskmarket_detail(&row)
            && (!matches!(intent, TaskDetailIntent::AssignAgent(_))
                || self.tm.raw_detail(&detail).is_some())
        {
            self.cache_resolved_taskmarket_detail(&detail, cx);
            self.select_row_id(detail.id.clone(), cx);
            if let TaskDetailIntent::AssignAgent(tool_id) = intent {
                self.prepare_taskmarket_agent_handoff(&detail, tool_id, cx);
            } else if launch {
                self.launch_isolated_taskmarket_draft_ready(&detail, w, cx);
            } else {
                self.notices.error = None;
                cx.notify();
            }
            return;
        }
        if !self
            .tm
            .live_rows
            .iter()
            .any(|r| r.id == row.id && r.chain_id == row.chain_id)
        {
            self.tm.live_rows.insert(0, row.clone());
            self.sync_tab_rows(WorkTabId::Taskmarket, cx);
        }
        self.select_taskmarket_id(row.id.clone());
        self.fetch_taskmarket_detail_for_row(row, intent, w, cx);
    }

    pub(crate) fn retry_pending_taskmarket_detail(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(p) = self.tm.pending_detail_retry.clone() {
            self.open_taskmarket_row(p.row, p.intent, w, cx);
        }
    }

    fn taskmarket_request(
        &self,
        op: TaskmarketFetchOp,
        s: &ServiceSnapshot,
        (locked, offline, tor_unavailable): (&str, &str, &str),
    ) -> Result<impl Future<Output = TaskmarketFetchOutcome> + use<>, String> {
        if s.locked {
            return Err(locked.into());
        }
        if s.offline_session_enforced || s.security_profile != SecurityProfile::PrivateCloud {
            return Err(offline.into());
        }
        let (tp, tu) = self.live_managed_tor_endpoint();
        if self.taskmarket_via_tor && (!s.tor_available || (tp.is_none() && tu.is_none())) {
            return Err(tor_unavailable.into());
        }
        let dir = self
            .data_dir()
            .ok_or_else(|| "Profile data directory is unavailable.".to_owned())?;
        Ok(execute_taskmarket_op(
            op,
            dir,
            s.security_profile,
            tp,
            tu,
            self.taskmarket_via_tor,
        ))
    }

    pub(super) fn work_guard(
        &self,
        domain_gen: u64,
        via_tor: bool,
        cx: &App,
    ) -> Option<GuardToken> {
        if !self.is_visible || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return None;
        }
        GuardToken::from_session(
            self.session.read(cx),
            domain_gen,
            Some(self.active_tab.slug()),
            via_tor,
        )
    }

    fn spawn_private_cloud_fetch<T: Send + 'static>(
        &mut self,
        snap: &ServiceSnapshot,
        msg: impl Into<String>,
        abort: Option<CancelTask>,
        work: impl Future<Output = T> + Send + 'static,
        on_res: impl FnOnce(&mut Self, T, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        let expected = (
            snap.service_generation,
            snap.policy_epoch,
            snap.tor_available,
        );
        self.invalidate_in_flight();
        let started = spawn_guarded(
            self,
            cx,
            &self.service,
            (&self.in_flight_abort, abort),
            move |this, cx| {
                let via_tor = match this.active_tab {
                    WorkTabId::Taskmarket => this.taskmarket_via_tor,
                    WorkTabId::Poidh => this.local.poidh_via_tor,
                    WorkTabId::Imd => this.local.imd_via_tor,
                    _ => false,
                };
                let token = this.work_guard(this.fetch_token.generation, via_tor, cx)?;
                (!token.offline
                    && token.profile == SecurityProfile::PrivateCloud
                    && (!via_tor || token.tor_available)
                    && (token.service_gen, token.policy_epoch, token.tor_available) == expected)
                    .then_some(token)
            },
            work,
            move |this, out, cx| {
                this.refresh_busy = false;
                on_res(this, out, cx);
                cx.notify();
            },
        );
        if started {
            self.refresh_busy = true;
            self.succeed(msg, cx);
        }
    }

    fn accept_taskmarket_detail(
        &mut self,
        detail: &WorkItemRow,
        raw: Option<RichTaskDetail>,
        cx: &App,
    ) {
        self.tm.pending_detail_retry = None;
        if let Some(raw) = raw {
            let cache = &mut self.tm.resolved_details_raw;
            if cache.len() >= 4 && !cache.contains_key(&detail.id) {
                cache.pop_first();
            }
            cache.insert(detail.id.clone(), raw);
        }
        self.cache_resolved_taskmarket_detail(detail, cx);
        self.select_taskmarket_id(detail.id.clone());
    }

    fn fetch_taskmarket_detail_for_row(
        &mut self,
        row: WorkItemRow,
        intent: TaskDetailIntent,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(snap) = self.visible_snapshot(cx) else {
            return;
        };
        let retry_intent = intent.clone();
        let retry = move |this: &mut Self, row: WorkItemRow, error: String, cx: &mut Cx| {
            this.tm.pending_detail_retry = Some(PendingTaskDetailRetry {
                row,
                intent: retry_intent,
                error: error.clone(),
            });
            this.fail(error, cx);
        };
        let op = TaskmarketFetchOp::Detail {
            task_id: row.id.clone(),
            link: row.identifier.clone(),
            expected_chain_id: row.chain_id,
        };
        let lm = "Unlock Cloak to load the full task brief.";
        let nm = "Full task brief unavailable while privacy mode blocks network calls. Switch to Cloud allowed and click Retry.";
        let tm = "Managed Tor daemon is not running yet. Start Tor or switch Tor to Direct, then click Retry.";
        let work = match self.taskmarket_request(op, &snap, (lm, nm, tm)) {
            Ok(v) => v,
            Err(error) => return retry(self, row, error, cx),
        };
        self.tm.pending_detail_retry = None;
        let msg = format!("Loading full brief for {}…", row.id);
        let win_h = w.window_handle();
        let finish = move |view: &mut Self, out: TaskmarketFetchOutcome, cx: &mut Cx| {
            if !cx.windows().contains(&win_h) {
                return;
            }
            view.tm.update_tap(out.tap_state);
            let Some(detail) = out.resolved_detail else {
                let error = out
                    .error
                    .unwrap_or_else(|| format!("Could not load full brief for {}.", row.id));
                return retry(view, row, error, cx);
            };
            view.accept_taskmarket_detail(&detail, out.resolved_raw, cx);
            if detail.flagged_untrusted {
                let error = out.error.unwrap_or_else(|| FLAGGED_BRIEF.into());
                return view.fail(error, cx);
            }
            if let TaskDetailIntent::AssignAgent(tool_id) = intent {
                view.prepare_taskmarket_agent_handoff(&detail, tool_id, cx);
            } else if intent == TaskDetailIntent::IsolatedChat {
                let Some(on_tab) = view.launch_isolated_taskmarket_draft_in_window(&detail, cx)
                else {
                    return;
                };
                let activated = cx
                    .update_window(win_h, |_, window, cx| {
                        on_tab && view.activate_taskmarket_draft(window, cx)
                    })
                    .unwrap_or(false);
                view.finish_isolated_taskmarket_draft_notice(&detail.id, activated, cx);
            } else {
                view.notices.notice = out.notice;
                view.notices.error = out.error;
            }
        };
        self.spawn_private_cloud_fetch(&snap, msg, None, work, finish, cx);
    }

    fn run_taskmarket_fetch(&mut self, op: TaskmarketFetchOp, cx: &mut Cx) {
        let Some(snap) = self.visible_snapshot(cx) else {
            return;
        };
        let is_all = matches!(op, TaskmarketFetchOp::RefreshAll(_));
        let is_search = matches!(op, TaskmarketFetchOp::Search(_));
        let lm = "Unlock Cloak before querying live Taskmarket listings.";
        let nm = "Taskmarket network requests are paused by your privacy mode. Switch to Cloud allowed in Settings.";
        let tm = "Managed Tor daemon is not running yet. Start Tor or switch Tor to Direct before retrying.";
        let work = match self.taskmarket_request(op, &snap, (lm, nm, tm)) {
            Ok(v) => v,
            Err(m) => return self.fail(m, cx),
        };
        let finish = move |view: &mut Self, out: TaskmarketFetchOutcome, cx: &mut Cx| {
            if out.resolved_detail.is_some() || view.selected_item_id.is_none() {
                view.tm.update_tap(out.tap_state);
            }
            if is_all && (out.rows.is_some() || out.highlighted.is_some()) {
                view.tm.resolved_details.clear();
                view.tm.resolved_details_raw.clear();
                view.tm.pending_detail_retry = None;
            }
            if let Some(rows) = out.rows {
                view.submitted_query = out.query;
                view.tm.live_rows = rows;
                view.sync_tab_rows(WorkTabId::Taskmarket, cx);
            }
            if let Some(d) = out.resolved_detail {
                if out.is_direct_lookup {
                    view.tm.pending_lookup_query = None;
                    if view.active_facet != "All"
                        && !d.facet.eq_ignore_ascii_case(&view.active_facet)
                    {
                        view.active_facet = "All".into();
                    }
                    view.reset_scroll();
                }
                view.accept_taskmarket_detail(&d, out.resolved_raw, cx);
            }
            if out.highlighted.is_some() || out.highlighted_partial_error.is_some() {
                view.tm.highlighted_partial_error = out.highlighted_partial_error;
            }
            if let Some(hl) = out.highlighted {
                view.tm.highlighted_rows = hl;
            }
            view.notices.notice = out.notice;
            view.notices.error = out.error;
        };
        self.spawn_private_cloud_fetch(
            &snap,
            "Loading live Taskmarket data…",
            None,
            work,
            finish,
            cx,
        );
        if is_search && self.refresh_busy {
            self.tm.pending_lookup_query = None;
        }
    }

    pub(crate) fn refresh_live_daemon_dots(
        &mut self,
        s: &AppSession,
        force: bool,
        allow_local_darkbloom: bool,
        cx: &mut Cx,
    ) {
        let in_break = self.break_ui_mode(cx) != BreakUiMode::Normal;
        if !self.is_visible || in_break || s.locked {
            if in_break || s.locked {
                self.live_dots.clear();
            } else {
                self.live_dots.cancel();
            }
            return;
        }
        if !force
            && (self.live_dots.slot.is_active()
                || self
                    .live_dots
                    .checked_at
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(10)))
        {
            return;
        }
        let local_host = is_apple_silicon_host(&self.service.platform_capabilities())
            && !self.service.is_fixture_mode();
        let data_dir = self.data_dir();
        let home_dir = data_dir.as_deref().map(|d| self.user_home_dir(d));
        let ant_ctx = self.antseed_mcp_ctx(s);
        let check_antseed = self.is_network_allowed(s);
        let db_ctx = self.darkbloom_mcp_ctx(s);
        let check_darkbloom = local_host
            && self.active_tab != WorkTabId::Darkbloom
            && (self.is_network_allowed(s) || allow_local_darkbloom);
        self.live_dots.cancel();
        spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &self.live_dots.slot.abort,
            |this, cx| this.work_guard(this.live_dots.slot.gen_id, false, cx),
            move |flag| {
                let cancelled = || flag.load(Ordering::Acquire);
                if cancelled() {
                    return None;
                }
                let antseed = data_dir
                    .as_deref()
                    .filter(|_| check_antseed)
                    .and_then(|dir| antseed_health(dir, &ant_ctx).ok())
                    .is_some_and(|r| antseed_activity(&r.health) != (false, false, false));
                if cancelled() {
                    return None;
                }
                let malibu = local_host && is_verified_malibu_owner_socket();
                if cancelled() {
                    return None;
                }
                let darkbloom = data_dir
                    .zip(home_dir)
                    .filter(|_| check_darkbloom)
                    .map(|(dir, home)| probe_darkbloom_running_blocking(&dir, &home, &db_ctx));
                Some((darkbloom, antseed, malibu))
            },
            |this, out, cx| {
                let Some((darkbloom, antseed, malibu)) = out.flatten() else {
                    return;
                };
                let dots = &mut this.live_dots;
                let darkbloom = darkbloom.unwrap_or(dots.darkbloom_running);
                let changed = dots.darkbloom_running != darkbloom
                    || dots.antseed_running != antseed
                    || dots.malibu_running != malibu;
                dots.darkbloom_running = darkbloom;
                dots.antseed_running = antseed;
                dots.malibu_running = malibu;
                dots.checked_at = Some(Instant::now());
                if changed {
                    cx.notify();
                }
            },
        );
    }

    pub(crate) fn is_work_tab_live_running(
        &self,
        tab: WorkTabId,
        s: &AppSession,
        cx: &App,
    ) -> bool {
        if self.break_ui_mode(cx) != BreakUiMode::Normal || s.locked {
            return false;
        }
        let caps = self.service.platform_capabilities();
        match tab {
            WorkTabId::Darkbloom => {
                if !is_apple_silicon_host(&caps) {
                    return false;
                }
                let have_panel_state = self.darkbloom.has_completed_probe
                    || self.darkbloom.telemetry.status.is_some()
                    || self.darkbloom.stale_reason.is_some()
                    || self.darkbloom.connection_error.is_some();
                if self.service.is_fixture_mode()
                    || (self.active_tab == WorkTabId::Darkbloom && have_panel_state)
                {
                    matches!(
                        self.live_darkbloom_lease_state().kind,
                        LeaseKind::Running(_)
                    )
                } else {
                    self.live_dots.darkbloom_running && self.detect_fg_preemption().is_none()
                }
            }
            WorkTabId::Antseed => self.live_dots.antseed_running,
            WorkTabId::Malibu => is_apple_silicon_host(&caps) && self.live_dots.malibu_running,
            _ => false,
        }
    }

    pub(crate) fn trigger_refresh(&mut self, cx: &mut Cx) {
        if !self.is_visible {
            return;
        }
        let sess = self.session.read(cx).clone();
        self.refresh_live_daemon_dots(&sess, true, true, cx);
        if self.active_tab == WorkTabId::Taskmarket && self.break_ui_mode(cx) == BreakUiMode::Normal
        {
            let op = TaskmarketFetchOp::RefreshAll(self.submitted_query.clone());
            return self.run_taskmarket_fetch(op, cx);
        }
        match self.active_tab {
            WorkTabId::Overview => self.refresh_overview_heatmap_async(&sess, true, cx),
            WorkTabId::Antseed => self.refresh_antseed_cockpit_async(&sess, true, cx),
            WorkTabId::Darkbloom => return self.refresh_darkbloom_state(cx),
            WorkTabId::Arkhai => return self.load_arkhai_snapshot(cx),
            WorkTabId::Bio => return self.load_bio_state(cx),
            WorkTabId::Pearl => return self.load_pearl_state(cx),
            WorkTabId::Poidh => return self.load_poidh_state(cx),
            WorkTabId::Imd => return self.load_imd_state(cx),
            WorkTabId::Malibu => return self.load_malibu_state(cx),
            _ => {}
        }
        let spec = self.active_tab.spec();
        let Some(snap) = self.snapshot_or_fail(cx) else {
            return;
        };
        let session = AppSession::from_snapshot(&snap);
        if snap.locked {
            self.sync_session_posture(&session, cx);
            return;
        }
        let online = self.is_network_allowed(&session);
        if spec.requires_private_cloud_online && !online {
            let m = format!(
                "{} refresh paused: global privacy mode blocks direct network calls.",
                spec.label
            );
            return self.fail(m, cx);
        }
        self.sync_session_posture(&session, cx);
        self.invalidate_in_flight();
        if let Some(d) = self.proposal_drawer.as_mut() {
            d.revalidate(
                WorkPosture::from_session(&session),
                self.fetch_token.revision,
            );
        }
        let m = format!(
            "{}: status synced (gen {}, epoch {}).",
            spec.label, snap.service_generation, snap.policy_epoch
        );
        self.succeed(m, cx);
    }

    pub(crate) fn open_proposal_for_row(&mut self, row: &WorkItemRow, cx: &mut Cx) {
        let locked = "Unlock Cloak before opening approval review.";
        let Some(snap) = self.unlocked_snapshot(locked, cx) else {
            return;
        };
        if let Some(cid) = row.chain_id
            && row.tab == WorkTabId::Taskmarket
            && let Some(m) = check_visa_tempo_collision(cid, &row.id, &self.visa_active_tempo_tasks)
        {
            return self.fail(m, cx);
        }
        if row.flagged_untrusted {
            return self.fail("Item is quarantined or flagged. Resolve locally first.", cx);
        }
        let op_id = row
            .proposal_operation_id
            .clone()
            .unwrap_or_else(|| format!("{}.review.v3", row.tab.slug()));
        let val = row
            .formatted_value()
            .unwrap_or_else(|| "Zero-fee / non-monetary".into());
        let mut lines = vec![
            ("Target".into(), row.title.clone()),
            ("Identifier".into(), row.identifier.clone()),
            ("Value".into(), val),
        ];
        if let Some(cid) = row.chain_id {
            lines.push(("Chain ID".into(), cid.to_string()));
        }
        lines.extend(row.detail_notes.iter().cloned());
        let eff_p = json!({
            "schema": "cloak.approval_binding.v3", "operationId": op_id, "tab": row.tab.slug(),
            "itemId": row.id, "identifier": row.identifier, "chainId": row.chain_id,
            "amountMicroUsd": row.amount_micro_usd, "policyEpoch": snap.policy_epoch,
            "serviceGeneration": snap.service_generation, "revision": self.fetch_token.revision,
        });
        let Ok(effect_digest_sha256) = cloak_core::jcs::sha256_prefixed_jcs(&eff_p) else {
            return self.fail("Failed to compute JCS digest.", cx);
        };
        let pos_p = json!({
            "policyEpoch": snap.policy_epoch, "serviceGeneration": snap.service_generation,
            "offlineSessionEnforced": snap.offline_session_enforced, "torAvailable": snap.tor_available,
            "securityProfile": snap.security_profile.as_str(),
        });
        let Ok(posture_hash) = cloak_core::jcs::sha256_prefixed_jcs(&pos_p) else {
            return self.fail("Failed to compute posture hash.", cx);
        };
        self.proposal_drawer = Some(WorkProposalDrawer {
            proposal_id: format!("prop-{}-{}", row.tab.slug(), row.id),
            row_id: row.id.clone(),
            tab: row.tab,
            chain_id: row.chain_id,
            operation_id: op_id,
            title: format!("{} · ApprovalBindingV3 Review", row.tab.spec().label),
            summary: row.subtitle.clone(),
            clear_sign_lines: lines,
            required_ack_text: format!(
                "I reviewed the exact effect digest, chain, and disclosure scope for {}.",
                row.id
            ),
            ack_checked: false,
            bound_revision: self.fetch_token.revision,
            posture: WorkPosture::from_snapshot(&snap),
            posture_hash,
            effect_digest_sha256,
            stale_reason: None,
            outcome_status: None,
        });
        self.notices.error = None;
        cx.notify();
    }

    fn finish_drawer_ok(&mut self, dm: String, notice: String, reload_arkhai: bool, cx: &mut Cx) {
        if let Some(d) = self.proposal_drawer.as_mut() {
            d.outcome_status = Some(dm);
        }
        if reload_arkhai {
            self.load_arkhai_snapshot(cx);
        }
        self.succeed(notice, cx);
    }

    pub(crate) fn approve_staged_proposal(&mut self, cx: &mut Cx) {
        let Some(snap) = self.snapshot_or_fail(cx) else {
            return;
        };
        let live_sess = AppSession::from_snapshot(&snap);
        let posture = WorkPosture::from_session(&live_sess);
        let revision = self.fetch_token.revision;
        let Some(drawer) = self.proposal_drawer.as_mut() else {
            return;
        };
        if !drawer.revalidate(posture, revision) {
            let reason = drawer.stale_reason.clone().unwrap_or_default();
            return self.fail(reason, cx);
        }
        let ds = drawer.clone();
        if let Some(r) = self.proposal_block_reason(&ds, &live_sess) {
            return self.fail(r, cx);
        }
        let op = ds.operation_id.as_str();
        if let Some(act) = op.strip_prefix("cloak_antseed_propose_action:") {
            let Some(dir) = self.data_dir() else {
                return self.fail("Profile data directory unavailable.", cx);
            };
            let mut extra = serde_json::Map::new();
            extra.insert("proposalId".into(), json!(ds.proposal_id));
            extra.insert("effectDigestSha256".into(), json!(ds.effect_digest_sha256));
            if act == "buyer_start" {
                extra.insert(
                    "requireVerifier".into(),
                    json!(self.local.antseed_require_verifier),
                );
                extra.insert(
                    "preparePinnedVerifier".into(),
                    json!(self.local.antseed_require_verifier),
                );
                if let Some(sel) = self.antseed_nav().selected_offer {
                    extra.insert("selectedOfferId".into(), json!(sel.offer_id));
                    extra.insert("selectedModelId".into(), json!(sel.model_id));
                }
            }
            let args = json!({
                "action": act,
                "destination": "antseed://base/8453",
                "summary": ds.summary,
                "arguments": Value::Object(extra),
                "maxCostMicroUsd": 0,
            });
            let ctx = self.antseed_mcp_ctx(&live_sess);
            return match dispatch_antseed_mcp_tool(
                &dir,
                "cloak_antseed_propose_action",
                &args,
                &ctx,
            ) {
                Ok(v) => {
                    let pid = vs(&v, &["proposalId"]).unwrap_or_else(|| "staged".into());
                    let sha = vs(&v, &["argsSha256"]).unwrap_or_default();
                    let dm = format!(
                        "Staged in Proposals Inbox ({pid} · {sha}) awaiting owner authorization."
                    );
                    let nm = format!(
                        "Antseed proposal {pid} staged via cloak_antseed_propose_action ({act})."
                    );
                    self.finish_drawer_ok(dm, nm, false, cx);
                }
                Err((_, c, m)) => self.fail(format!("Antseed proposal rejected ({c}): {m}"), cx),
            };
        }
        let is_ark = matches!(
            op,
            "arkhai.erc7730_lock.v3"
                | "arkhai.erc7730_reclaim.v3"
                | "arkhai.approve_agent_proposal.v3"
        );
        if is_ark {
            return self.execute_arkhai_approved_drawer(&ds, cx);
        }
        if op == "poidh.review_prepared_tx.v3" && self.break_ui_mode(cx) == BreakUiMode::Normal {
            return self.execute_poidh_approved_drawer(&ds, cx);
        }
        let dm = format!(
            "Local preview only — not queued in Proposals Inbox or broadcast (ApprovalBindingV3 JCS SHA-256, epoch {}, gen {}).",
            snap.policy_epoch, snap.service_generation
        );
        self.finish_drawer_ok(
            dm,
            format!("Local preview staged for {op} (not queued)."),
            false,
            cx,
        );
    }

    pub(crate) fn decline_staged_proposal(&mut self, cx: &mut Cx) {
        let Some(ds) = self.proposal_drawer.clone() else {
            return;
        };
        if ds.operation_id == "arkhai.approve_agent_proposal.v3"
            && self.break_ui_mode(cx) == BreakUiMode::Normal
        {
            let locked = "Unlock Cloak before declining an Arkhai proposal.";
            if self.unlocked_snapshot(locked, cx).is_none() {
                return;
            }
            let Some(journal) = self.proposal_journal(cx) else {
                return;
            };
            if let Err(e) = journal.resolve_proposal(&ds.row_id, false, chrono::Utc::now()) {
                return self.fail(format!("Proposal decline failed: {e}"), cx);
            }
            self.proposal_drawer = None;
            self.load_arkhai_snapshot(cx);
            self.succeed(format!("Declined Arkhai proposal {}.", ds.row_id), cx);
            return;
        }
        if ds.operation_id == "poidh.review_prepared_tx.v3"
            && self.break_ui_mode(cx) == BreakUiMode::Normal
        {
            return self.dismiss_poidh_approved_drawer(&ds, cx);
        }
        self.proposal_drawer = None;
        self.notices.notice = Some("Local preview dismissed with zero effect.".into());
        cx.notify();
    }

    pub(crate) fn batch_reconcile_active_tab(&mut self, cx: &mut Cx) {
        let locked = "Unlock Cloak before inspecting pending Work operations.";
        let Some(snap) = self.unlocked_snapshot(locked, cx) else {
            return;
        };
        let normal = self.break_ui_mode(cx) == BreakUiMode::Normal;
        if normal && self.active_tab == WorkTabId::Darkbloom {
            let l = self.live_darkbloom_lease_state();
            return self.succeed(format!("Darkbloom: {} — {}", l.badge, l.detail), cx);
        }
        if normal && self.active_tab == WorkTabId::Taskmarket {
            return self.tm_reconcile_all_ops(cx);
        }
        let tab = self.active_tab;
        let lbl = tab.spec().label;
        if normal
            && tab != WorkTabId::Poidh
            && let Some((loaded, error)) = self.local_load_status(tab)
        {
            if let Some(reason) = error {
                return self.fail(format!("{lbl} snapshot error: {reason}"), cx);
            }
            if !loaded {
                let resource = pick(tab == WorkTabId::Arkhai, "snapshot", "local state");
                let message =
                    format!("{lbl} {resource} not loaded yet — click Load Snapshot first.");
                return self.succeed(message, cx);
            }
            if tab == WorkTabId::Arkhai
                && let Some(snapshot) = self.arkhai.snapshot.loaded()
            {
                let graph = &snapshot.action_graph;
                let in_flight = graph.in_flight_tx_count;
                let reclaimable = snapshot.reclaimable_deal_count;
                let pending = snapshot.pending_proposal_count;
                let expired = graph.expired_demand_count;
                let message = if in_flight + reclaimable + pending + expired == 0 {
                    let count = snapshot.deals.len();
                    format!(
                        "Arkhai SCM loaded ({count} deals): 0 in-flight, 0 reclaimable, 0 pending proposals."
                    )
                } else {
                    format!(
                        "Arkhai SCM: {in_flight} in-flight, {reclaimable} reclaimable, {pending} pending proposals, {expired} expired."
                    )
                };
                return self.succeed(message, cx);
            }
        }
        if normal && tab == WorkTabId::Poidh {
            return self.reconcile_poidh_pending_ops(cx);
        }
        let online = !snap.offline_session_enforced
            && snap.security_profile == SecurityProfile::PrivateCloud;
        if self.active_tab.spec().requires_private_cloud_online && !online {
            return self.fail(
                "Reconciliation paused while Offline Session or non-Cloud mode is active.",
                cx,
            );
        }
        let p = self.pending_reconcile_count(self.active_tab, cx);
        let msg = if p == 0 {
            format!(
                "No pending operations awaiting reconciliation in {lbl} (service gen {}).",
                snap.service_generation
            )
        } else {
            format!(
                "{} awaiting reconciliation in {lbl}.",
                human_plural(p, "operation", "operations")
            )
        };
        self.succeed(msg, cx);
    }

    pub(crate) fn launch_isolated_taskmarket_draft(
        &mut self,
        row: &WorkItemRow,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.open_taskmarket_row(row.clone(), TaskDetailIntent::IsolatedChat, w, cx);
    }

    pub(super) fn launch_isolated_taskmarket_draft_in_window(
        &mut self,
        row: &WorkItemRow,
        cx: &mut Cx,
    ) -> Option<bool> {
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            return None;
        }
        self.unlocked_snapshot(
            "Unlock Cloak before opening an isolated Taskmarket draft.",
            cx,
        )?;
        if row.flagged_untrusted {
            self.fail(FLAGGED_BRIEF, cx);
            return None;
        }
        let draft = IsolatedTaskmarketDraft::build(
            &row.id,
            &row.title,
            row.chain_id,
            row.public_brief.as_ref(),
            &row.subtitle,
        )
        .map_err(|error| self.fail(error, cx))
        .ok()?;
        debug_assert!(draft.invariants_hold());
        let _ = self.service.workspace_open_isolated_work_thread(
            "taskmarket",
            &draft.task_id,
            &draft.prompt_body,
        );
        self.select_taskmarket_id(row.id.clone());
        self.tm.last_isolated_draft = Some(draft);
        self.tm.pending_detail_retry = None;
        Some(self.active_tab == WorkTabId::Taskmarket)
    }

    pub(super) fn finish_isolated_taskmarket_draft_notice(
        &mut self,
        row_id: &str,
        activated: bool,
        cx: &mut Cx,
    ) {
        let m = if activated {
            format!(
                "Opened isolated Local Chat thread for {row_id} (personal AI Profile & Memory excluded)."
            )
        } else {
            format!("Taskmarket draft prepared in Chat for {row_id}.")
        };
        self.succeed(m, cx);
    }

    fn launch_isolated_taskmarket_draft_ready(
        &mut self,
        row: &WorkItemRow,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(on_tm_tab) = self.launch_isolated_taskmarket_draft_in_window(row, cx) else {
            return;
        };
        let activated = on_tm_tab && self.activate_taskmarket_draft(w, cx);
        self.finish_isolated_taskmarket_draft_notice(&row.id, activated, cx);
    }

    fn activate_taskmarket_draft(&self, w: &mut Window, cx: &mut App) -> bool {
        self.workspace.upgrade().is_some_and(|ws| {
            ws.update(cx, |ws, cx| {
                if !ws.should_activate_taskmarket_draft(cx) {
                    return false;
                }
                ws.select_sphere(CloakSphere::Chat, w, cx);
                true
            })
        })
    }

    pub(crate) fn set_arkhai_sub_tab(&mut self, tab: ArkhaiSubTab, cx: &mut Cx) {
        self.arkhai.sub_tab = tab;
        self.arkhai.confirming_clear_deals = false;
        cx.notify();
    }

    pub(crate) fn load_arkhai_snapshot(&mut self, cx: &mut Cx) {
        let session = self.session.read(cx);
        if session.locked {
            return;
        }
        let pos = Self::arkhai_posture_sess(session);
        let build = move |dir: &Path, _: &Path| {
            let snap = ArkhaiJournal::open(dir)
                .and_then(|j| j.snapshot_readonly(pos, chrono::Utc::now()))
                .map_err(|e| e.to_string())?;
            let n = human_plural(snap.deals.len(), "deal", "deals");
            let m = format!(
                "Loaded Arkhai SCM snapshot ({n}, {} pending approval).",
                snap.pending_proposal_count
            );
            Ok((snap, m))
        };
        self.run_local_load(
            WorkTabId::Arkhai,
            "Arkhai snapshot failed",
            build,
            |t, st| t.arkhai.snapshot = st,
            cx,
        );
    }

    pub(crate) fn update_arkhai_config(
        &mut self,
        net: Option<ArkhaiNetwork>,
        live: Option<bool>,
        cx: &mut Cx,
    ) {
        let lk = "Unlock Cloak before changing Arkhai SCM settings.";
        let update = |j: &ArkhaiJournal| j.update_config(net, live, None, None);
        self.mutate_arkhai_journal(lk, "Could not update Arkhai settings", update, |_| None, cx);
    }

    pub(crate) fn set_arkhai_domain_filter(&mut self, domain: Option<ScmDomainKind>, cx: &mut Cx) {
        self.arkhai.domain_filter = domain;
        cx.notify();
    }

    pub(crate) fn ensure_or_rotate_arkhai_identity(&mut self, rotate: bool, cx: &mut Cx) {
        let lk = "Unlock Cloak before managing Arkhai identity.";
        let Some(dir) = self.unlocked_data_dir(lk, cx) else {
            return;
        };
        let result = match rotate {
            true => rotate_identity(&dir).map(|(id, _)| id),
            false => ensure_identity(&dir).map(|(id, _)| id),
        };
        let principal = match result {
            Ok(id) => end_truncate(&id.principal, 34),
            Err(e) => return self.fail(e.to_string(), cx),
        };
        self.load_arkhai_snapshot(cx);
        self.succeed(format!("Arkhai identity ready · {principal}"), cx);
    }

    pub(crate) fn add_arkhai_registry(&mut self, url: String, cx: &mut Cx) {
        let lk = "Unlock Cloak before adding a registry.";
        let save = |j: &ArkhaiJournal| j.upsert_registry(ScmRegistryEntry::new(&url));
        let ok = |_| Some("Saved SCM registry.".into());
        self.mutate_arkhai_journal(lk, "Could not save registry", save, ok, cx);
    }

    pub(crate) fn remove_arkhai_registry(&mut self, url: &str, cx: &mut Cx) {
        let lk = "Unlock Cloak before removing a registry.";
        let remove = |j: &ArkhaiJournal| j.remove_registry(url);
        let ok = |_| Some("Removed SCM registry.".into());
        self.mutate_arkhai_journal(lk, "Could not remove registry", remove, ok, cx);
    }

    pub(crate) fn fetch_arkhai_live_listings(&mut self, cx: &mut Cx) {
        let lk = "Unlock Cloak before fetching live Arkhai listings.";
        let Some(snap) = self.unlocked_visible_snap(lk, cx) else {
            return;
        };
        let pos = Self::arkhai_posture_sess(&AppSession::from_snapshot(&snap));
        if !pos.allowed {
            let paused = "Arkhai live listings paused.";
            return self.fail(pos.block_reason.unwrap_or_else(|| paused.into()), cx);
        }
        let snapshot = self.arkhai.snapshot.loaded();
        let entries = snapshot
            .map(|s| s.config.effective_registries())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec![ScmRegistryEntry::new(DEFAULT_ARKHAI_REGISTRY_URL)]);
        let dir = self.data_dir();
        let domain = self.arkhai.domain_filter;
        let default_hours = self.arkhai.router_hours.max(1);
        let (security_profile, offline) = (snap.security_profile, snap.offline_session_enforced);
        let work = async move {
            let signer = dir.as_deref().map(load_signer).transpose();
            let signer = signer.map_err(|e| e.to_string())?.flatten();
            let query = ScmDiscoveryQuery {
                domain,
                default_hours,
                force_refresh: true,
                ..Default::default()
            };
            let ctx = ScmDiscoveryContext {
                security_profile,
                offline,
                now: chrono::Utc::now(),
                allow_loopback_http: false,
                read_api_key: None,
            };
            let value = discover_registries(&entries, signer.as_ref(), &query, ctx)
                .await
                .map_err(|e| e.to_string())?;
            let n = value.catalog_entries.len().max(value.listings.len());
            let count = human_plural(n, "listing", "listings");
            Ok((value, format!("Fetched {count} from Arkhai SCM.")))
        };
        let assign = |view: &mut Self, state| view.arkhai.orderbook = state;
        let finish = Self::load_completion("Arkhai orderbook fetch failed", assign, |_, _| {});
        self.spawn_private_cloud_fetch(
            &snap,
            "Loading live SCM orderbook…",
            None,
            work,
            finish,
            cx,
        );
    }

    pub(crate) fn run_arkhai_route_intent(&mut self, cx: &mut Cx) {
        let s = self.session.read(cx).clone();
        let req = ComputeIntentRequest {
            workload_label: format!(
                "{} GB compute burst ({} h)",
                self.arkhai.router_vram_gb, self.arkhai.router_hours
            ),
            required_vram_gb: self.arkhai.router_vram_gb,
            hours: self.arkhai.router_hours,
            max_budget_cents: 0,
            prefer_private_weights: self.arkhai.router_private_weights,
            needs_dedicated_vm: self.arkhai.router_dedicated_vm,
            host_ram_gb_override: None,
            security_profile: s.security_profile,
            offline_session_enforced: s.offline_session_enforced,
            has_tor_socket: s.tor_available,
        };
        let rec = route_compute_intent(&req);
        let h = rec.headline.clone();
        self.arkhai.route = Some(rec);
        self.succeed(h, cx);
    }

    pub(crate) fn run_arkhai_extract_quotes(&mut self, sample_fb: bool, cx: &mut Cx) {
        let raw = self.filter_query.trim();
        let sample = "seller-alpha: 1x H200 $3.10/hr 4h dedicated non-preemptible fees $0.50\nseller-beta: 1x H100 $2.35/hr 4h fixed-term";
        let input = pick(raw.is_empty() && sample_fb, sample, raw);
        if input.is_empty() {
            return self.fail(
                "Paste a compute quote above, or run the local sample scrub.",
                cx,
            );
        }
        let hrs = self.arkhai.router_hours.max(1);
        match extract_and_scrub_quotes(input, ArkhaiGpu::H200, 1, hrs, chrono::Utc::now(), &[], &[])
        {
            Ok(res) => {
                let (bad, n) = (
                    res.injection_flagged || res.disclosure_blocked,
                    res.rows.len(),
                );
                self.arkhai.extraction = Some(res);
                if bad {
                    self.fail("Quote input blocked by local prompt-injection or secret disclosure checks.", cx);
                } else {
                    let q = human_plural(n, "quote", "quotes");
                    self.succeed(
                        format!("Scrubbed & extracted {q} locally (0 bytes sent)."),
                        cx,
                    );
                }
            }
            Err(e) => self.fail(format!("Quote extraction failed: {e}"), cx),
        }
    }

    pub(crate) fn stage_arkhai_deal(&mut self, p: ArkhaiDealStageParams, cx: &mut Cx) {
        let (net, requested_live) = self
            .arkhai
            .snapshot
            .loaded()
            .map(|s| (s.config.network, s.config.live_mode))
            .unwrap_or((ArkhaiNetwork::EthereumMainnet, false));
        let live = requested_live && net.live_escrow_supported();
        let ro_down = requested_live && !live;
        let req = CreateDealRequest {
            reference: p.reference,
            gpu: p.gpu,
            gpu_count: p.gpu_count.max(1),
            hours: p.hours.max(1),
            hourly_vm_cents: p.hourly_vm_cents.max(1),
            fees_cents: p.fees_cents,
            arbiter_kind: cloak_core::arkhai::ArbiterKind::HardwareTruthProbe,
            reclaim_deadline_utc: None,
            contract_address: live
                .then(|| net.escrow_contract().map(str::to_string))
                .flatten(),
            chain_id: Some(net.chain_id()),
            live_broadcast: live,
            proposal_source: Some("Cloak Desktop Work".into()),
        };
        let ok = move |d: AlkahestDeal| {
            let id = d.deal_id;
            let nl = d.network.label();
            let m = if d.live_broadcast {
                format!("Staged {id} (Live On-Chain on {nl}) — open Review & Lock to verify pins.")
            } else if ro_down {
                format!("Staged {id} (Local Simulation — {nl} is read-only) — open Review & Lock.")
            } else {
                format!("Staged {id} (Local Simulation) — open Review & Lock to authorize.")
            };
            Some(m)
        };
        let lk = "Unlock Cloak before staging an Arkhai deal.";
        self.mutate_arkhai_journal(
            lk,
            "Could not stage Arkhai deal",
            |j| j.create_deal(req, chrono::Utc::now()),
            ok,
            cx,
        );
        if self.notices.error.is_none() {
            self.arkhai.sub_tab = ArkhaiSubTab::Deals;
            cx.notify();
        }
    }

    pub(crate) fn open_arkhai_deal_drawer(
        &mut self,
        deal: &AlkahestDeal,
        op_id: &'static str,
        cx: &mut Cx,
    ) {
        let mut row = WorkItemRow::from_arkhai_deal(deal);
        row.proposal_operation_id = Some(op_id.into());
        self.open_proposal_for_row(&row, cx);
    }
    pub(crate) fn open_arkhai_proposal_drawer(&mut self, prop: &AgentDealProposal, cx: &mut Cx) {
        self.open_proposal_for_row(&WorkItemRow::from_arkhai_proposal(prop), cx);
    }

    fn execute_arkhai_approved_drawer(&mut self, ds: &WorkProposalDrawer, cx: &mut Cx) {
        let Some(journal) = self.proposal_journal(cx) else {
            return;
        };
        let now = chrono::Utc::now();
        let get_deal = || {
            journal
                .get_deal(&ds.row_id)
                .map_err(|_| "Arkhai deal not found.".to_owned())
        };
        let res: Result<(String, bool), String> = match ds.operation_id.as_str() {
            "arkhai.approve_agent_proposal.v3" => journal
                .resolve_proposal(&ds.row_id, true, now)
                .map(|(_, d)| {
                    let m = d.map_or_else(
                        || "Proposal approved.".into(),
                        |d| format!("Staged deal {} as Demand (no funds locked).", d.deal_id),
                    );
                    (m, true)
                })
                .map_err(|e| format!("Proposal approval failed: {e}")),
            "arkhai.erc7730_lock.v3" => (|| {
                let d = get_deal()?;
                if d.live_broadcast {
                    if is_arkhai_deal_in_flight(&d) {
                        return Err("A live tx is already in flight for this deal.".into());
                    }
                    if d.stage != AlkahestStage::Demand {
                        return Err("Live escrow lock requires Demand stage.".into());
                    }
                    if d.approve_tx_hash.is_some()
                        || d.escrow_tx_hash.is_some()
                        || d.escrow_uid.is_some()
                    {
                        return Err("Live approval or escrow tx already recorded.".into());
                    }
                    verify_arkhai_live_pin(&d, "Live")?;
                    if deadline_passed(&d.terms.reclaim_deadline_utc, now) != Some(false) {
                        return Err("Deal reclaim deadline passed; re-stage fresh terms.".into());
                    }
                    if d.step_a_approved_at_utc.is_none() {
                        journal
                            .approve_step_a(&d.deal_id, &d.terms.approval_digest_a, now)
                            .map_err(|e| format!("Step A binding failed: {e}"))?;
                    }
                    let nl = d.network.label();
                    let m = format!(
                        "Verified ERC-7730 pin on {nl} & recorded Step A for {}. On-chain broadcast requires hardware/EOA signing.",
                        d.deal_id
                    );
                    Ok((m, true))
                } else {
                    let approved = if d.step_a_approved_at_utc.is_none() {
                        journal
                            .approve_step_a(&d.deal_id, &d.terms.approval_digest_a, now)
                            .map_err(|e| format!("Escrow lock failed: {e}"))?
                    } else {
                        d
                    };
                    let locked = journal
                        .approve_step_b(
                            &approved.deal_id,
                            &approved.terms.approval_digest_b,
                            true,
                            false,
                            now,
                        )
                        .map_err(|e| format!("Escrow lock failed: {e}"))?;
                    let (a, st) = (
                        format_usd_cents(locked.terms.total_cents),
                        arkhai_stage_label(locked.stage),
                    );
                    Ok((
                        format!("Locked simulation escrow {} ({a} · {st}).", locked.deal_id),
                        true,
                    ))
                }
            })(),
            "arkhai.erc7730_reclaim.v3" => (|| {
                let d = get_deal()?;
                if d.live_broadcast {
                    if is_arkhai_deal_in_flight(&d) {
                        return Err("A live reclaim tx is already pending.".into());
                    }
                    if !matches!(
                        d.stage,
                        AlkahestStage::Reclaimable | AlkahestStage::Disputed
                    ) {
                        return Err("Live reclaim requires Reclaimable or Disputed stage.".into());
                    }
                    verify_arkhai_live_pin(&d, "Live reclaim")?;
                    match deadline_passed(&d.terms.reclaim_deadline_utc, now) {
                        None => return Err("Invalid reclaimDeadlineUtc.".into()),
                        Some(false) => {
                            return Err(format!(
                                "On-chain reclaim unlocks after {} UTC.",
                                d.terms.reclaim_deadline_utc
                            ));
                        }
                        Some(true) => {}
                    }
                    if d.escrow_uid.as_deref().is_none_or(|u| u.trim().is_empty()) {
                        return Err("Missing on-chain escrowUid.".into());
                    }
                    let nl = d.network.label();
                    let m = format!(
                        "Live reclaim preconditions verified for {} on {nl}. Submit via dedicated EOA wallet signer.",
                        d.deal_id
                    );
                    Ok((m, false))
                } else {
                    let reclaimed = journal
                        .settle_or_reclaim(&d.deal_id, "reclaim", now)
                        .map_err(|e| format!("Escrow reclaim failed: {e}"))?;
                    Ok((
                        format!(
                            "Reclaimed simulation escrow {} (100% cap recovered).",
                            reclaimed.deal_id
                        ),
                        true,
                    ))
                }
            })(),
            _ => return,
        };
        match res {
            Ok((m, rl)) => self.finish_drawer_ok(m.clone(), m, rl, cx),
            Err(e) => self.fail(e, cx),
        }
    }

    pub(crate) fn verify_arkhai_deal_hardware(&mut self, id: &str, cx: &mut Cx) {
        let Some(dir) =
            self.unlocked_data_dir("Unlock Cloak before running hardware verification.", cx)
        else {
            return;
        };
        let Ok(j) = ArkhaiJournal::open(&dir) else {
            return self.fail("Could not open Arkhai journal.", cx);
        };
        let Ok(deal) = j.get_deal(id) else {
            return self.fail("Deal not found.", cx);
        };
        let raw = self.filter_query.trim();
        if raw.is_empty() {
            let (gpu, vram) = (
                deal.terms.gpu.as_str(),
                deal.terms.gpu.expected_min_vram_gb(),
            );
            let hint = if deal.terms.gpu_count > 1 {
                let n = deal.terms.gpu_count;
                format!(
                    "Paste {n} nvidia-smi lines separated by ';' (e.g. 'NVIDIA {gpu}, {vram} GiB, ECC Enabled; ...') above."
                )
            } else {
                format!(
                    "Paste nvidia-smi output (e.g. 'NVIDIA {gpu}, {vram} GiB, ECC Enabled') above."
                )
            };
            return self.fail(hint, cx);
        }
        let norm = if !raw.contains('\n') && raw.contains(';') {
            raw.replace(';', "\n")
        } else {
            raw.to_owned()
        };
        let probe = HardwareProbeInput {
            raw_text: Some(norm),
            ..Default::default()
        };
        match j.record_hardware_probe(id, &probe, chrono::Utc::now()) {
            Ok(up) => {
                let ok = up.hardware_report.as_ref().is_some_and(|r| r.passed);
                self.load_arkhai_snapshot(cx);
                let (r, st) = (pick(ok, "PASS", "DISPUTED"), arkhai_stage_label(up.stage));
                self.succeed(
                    format!("Hardware Truth for {}: {r} ({st}).", up.deal_id),
                    cx,
                );
            }
            Err(e) => self.fail(format!("Hardware probe failed: {e}"), cx),
        }
    }

    pub(crate) fn settle_arkhai_simulation_deal(&mut self, id: &str, cx: &mut Cx) {
        let lk = "Unlock Cloak before settling an Arkhai deal.";
        let f = |j: &ArkhaiJournal| j.settle_or_reclaim(id, "settle", chrono::Utc::now());
        let ok = |d: AlkahestDeal| Some(format!("Settled simulation deal {}.", d.deal_id));
        self.mutate_arkhai_journal(lk, "Could not settle deal", f, ok, cx);
    }

    pub(crate) fn inspect_arkhai_deal_plan(&mut self, deal: &AlkahestDeal, cx: &mut Cx) {
        let pos = Self::arkhai_posture_sess(self.session.read(cx));
        let node = build_ephemeral_node_spec(deal, "Qwen/Qwen3-32B-FP8", "vllm", &pos);
        let note = build_shielded_funding_plan(deal)
            .map(|p| format!("{} · {}", p.privacy_rail, p.ephemeral_buyer_note))
            .unwrap_or_else(|e| e.to_string());
        self.succeed(
            format!(
                "{}: {} ({}) · {note}",
                deal.deal_id, node.engine, node.transport
            ),
            cx,
        );
    }

    pub(crate) fn dismiss_arkhai_deal(&mut self, id: &str, cx: &mut Cx) {
        let lk = "Unlock Cloak before dismissing an Arkhai deal.";
        self.mutate_arkhai_journal(
            lk,
            "Could not dismiss deal",
            |j| j.dismiss_deal(id),
            |_| Some(format!("Dismissed unstaged deal {id}.")),
            cx,
        );
    }
    pub(crate) fn arm_clear_arkhai_deals(&mut self, armed: bool, cx: &mut Cx) {
        self.arkhai.confirming_clear_deals = armed;
        cx.notify();
    }

    pub(crate) fn confirm_clear_arkhai_deals(&mut self, cx: &mut Cx) {
        if !self.arkhai.confirming_clear_deals {
            return;
        }
        self.arkhai.confirming_clear_deals = false;
        let Some(dir) =
            self.unlocked_data_dir("Unlock Cloak before clearing the Arkhai journal.", cx)
        else {
            return;
        };
        let blk = "Cannot clear Arkhai journal while on-chain transactions are in flight.";
        if self
            .arkhai
            .snapshot
            .loaded()
            .is_some_and(|s| s.action_graph.in_flight_tx_count > 0)
        {
            return self.fail(blk, cx);
        }
        let pos = Self::arkhai_posture_sess(self.session.read(cx));
        match ArkhaiJournal::open(&dir).and_then(|j| j.snapshot_readonly(pos, chrono::Utc::now())) {
            Ok(live) if live.action_graph.in_flight_tx_count > 0 => {
                self.arkhai.snapshot = LiveLoadState::Loaded(live);
                self.sync_tab_rows(WorkTabId::Arkhai, cx);
                return self.fail(blk, cx);
            }
            Err(e) => {
                return self.fail(
                    format!("Could not verify Arkhai journal before clear: {e}"),
                    cx,
                );
            }
            Ok(_) => {}
        }
        match ArkhaiJournal::open(&dir).and_then(|j| j.clear_journal()) {
            Ok(()) => {
                clear_live_orderbook_cache();
                self.arkhai.orderbook = LiveLoadState::NotLoaded;
                self.load_arkhai_snapshot(cx);
                self.succeed("Cleared local Arkhai deals and proposals.", cx);
            }
            Err(e) => self.fail(format!("Could not clear Arkhai journal: {e}"), cx),
        }
    }

    pub(crate) fn reject_arkhai_proposal(&mut self, id: &str, cx: &mut Cx) {
        let lk = "Unlock Cloak before rejecting an agent proposal.";
        let f = |j: &ArkhaiJournal| j.resolve_proposal(id, false, chrono::Utc::now());
        let ok =
            |(p, _): (AgentDealProposal, _)| Some(format!("Rejected proposal {}.", p.proposal_id));
        self.mutate_arkhai_journal(lk, "Could not reject proposal", f, ok, cx);
    }

    fn clear_bio_workspace(&mut self, cx: &App) {
        self.local.bio_slot.cancel();
        self.local.bio = LiveLoadState::NotLoaded;
        self.local.bio_preview = None;
        self.sync_tab_rows(WorkTabId::Bio, cx);
        if self.active_tab == WorkTabId::Bio {
            self.selected_item_id = None;
            self.notices.clear();
        }
    }

    fn run_bio_task<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(&Path) -> Result<T, String> + Send + 'static,
        apply: impl FnOnce(&mut Self, Result<T, String>, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        if self.local.bio_slot.busy
            || self.session.read(cx).locked
            || self.break_ui_mode(cx) != BreakUiMode::Normal
        {
            return;
        }
        self.local.bio_slot.cancel();
        let dir = self.data_dir();
        self.local.bio_slot.busy = spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &self.local.bio_slot.abort,
            |v, cx| {
                (v.active_tab == WorkTabId::Bio)
                    .then(|| v.work_guard(v.local.bio_slot.gen_id, false, cx))
                    .flatten()
            },
            move |_| {
                let dir = dir.ok_or("Profile data directory is unavailable.")?;
                work(&dir)
            },
            move |view, result, cx| {
                view.local.bio_slot.finish();
                let mapped = result.unwrap_or_else(|| Err("Bio background task cancelled.".into()));
                apply(view, mapped, cx);
            },
        );
        cx.notify();
    }

    pub(crate) fn load_bio_state(&mut self, cx: &mut Cx) {
        let build = |dir: &Path| {
            let notebooks = NotebookService::open_live(dir)
                .map_err(|e| e.to_string())?
                .list()
                .to_vec();
            let hub_config = load_hub_config(dir);
            let runtime_config = read_json_or_default(dir, "science/config.json", 1)?;
            let identities = ScienceController::open(dir)
                .map_err(|e| e.to_string())?
                .identities();
            let operations = ScienceOpJournal::open_live(dir)
                .map_err(|e| e.to_string())?
                .list()
                .to_vec();
            let labs: Vec<Value> = read_json_or_default(dir, "science/local-labs.json", 2)?;
            let drafts: Vec<Value> = read_json_or_default(dir, "science/openlabs-drafts.json", 2)?;
            let cached: Vec<Value> = read_json_or_default(dir, "science/research-cache.json", 2)?;
            let nb_n = human_plural(notebooks.len(), "notebook", "notebooks");
            let op_n = human_plural(operations.len(), "science op", "science ops");
            let ro = BioLocalReadout {
                notebooks,
                hub_config,
                identities,
                operations,
                local_labs_count: labs.len(),
                openlabs_drafts_count: drafts.len(),
                cached_research_count: cached.len(),
                runtime_config,
            };
            Ok((ro, format!("Loaded {nb_n} and {op_n}.")))
        };
        let apply = |v: &mut Self, result, cx: &mut Cx| {
            let finish =
                Self::load_completion("Bio load failed", |v, s| v.local.bio = s, |_, _| {});
            finish(v, result, cx);
            v.sync_tab_rows(WorkTabId::Bio, cx);
        };
        self.run_bio_task(build, apply, cx);
    }

    pub(crate) fn evaluate_bio_gate(&self, s: &AppSession) -> ScienceNetworkGate {
        let (tp, tu) = self.live_managed_tor_endpoint();
        let defaults = ScienceRuntimeConfig::default();
        let config = self
            .local
            .bio
            .loaded()
            .map_or(&defaults, |bio| &bio.runtime_config);
        let p = s.tor_available.then_some(tp).flatten();
        let u = s.tor_available.then_some(tu.as_deref()).flatten();
        ScienceNetworkGate::evaluate(
            s.security_profile,
            s.offline_session_enforced,
            config.privacy_profile,
            config.require_tor,
            p,
            u,
            config.allow_anon_public_reads,
        )
    }

    pub(crate) fn preview_bio_template(&mut self, kind: NotebookTemplateKind, cx: &mut Cx) {
        let (deps, cells) = (kind.dependencies(), build_template_cells(kind));
        let src = render_marimo_source(kind.default_title(), &deps, &cells);
        let wasm = check_wasm_compatibility(&deps, &src);
        let note = if wasm.compatible {
            "Pure Python stdlib (WASM compatible)".into()
        } else {
            format!(
                "Native Python required ({})",
                wasm.incompatible_packages.join(", ")
            )
        };
        self.local.bio_preview = Some(BioTemplatePreview {
            title: kind.default_title().into(),
            cell_count: cells.len(),
            byte_len: src.len(),
            wasm_compatible: wasm.compatible,
            wasm_note: note,
            source_excerpt: src.lines().take(6).collect::<Vec<_>>().join(" | "),
        });
        let m = format!(
            "Previewed {} in memory (0 bytes written to disk).",
            kind.default_title()
        );
        self.succeed(m, cx);
    }

    pub(crate) fn stage_bio_template_notebook(&mut self, kind: NotebookTemplateKind, cx: &mut Cx) {
        self.run_bio_task(
            move |dir| {
                NotebookService::open_live(dir)
                    .and_then(|mut s| s.create_from_template(kind, None))
                    .map_err(|e| e.to_string())
            },
            |view, result, cx| match result {
                Ok(doc) => {
                    view.succeed(format!("Staged '{}' with networking off.", doc.title), cx);
                    view.load_bio_state(cx);
                }
                Err(e) => view.fail(format!("Could not stage notebook: {e}"), cx),
            },
            cx,
        );
    }

    pub(super) fn pearl_door_port(&self, cx: &App) -> u16 {
        match self.host_readonly.read(cx).host.door_port {
            0 => cloak_core::state::DEFAULT_DOOR_PORT,
            port => port,
        }
    }

    pub(crate) fn load_pearl_state(&mut self, cx: &mut Cx) {
        let (sess, port) = (self.session.read(cx).clone(), self.pearl_door_port(cx));
        let build = move |dir: &Path, home: &Path| {
            let now = chrono::Utc::now();
            let parsed =
                read_bounded_json::<PearlPersistedState>(&pearl_state_path(dir), 4 * 1024 * 1024)
                    .map_err(|e| format!("Could not parse pearl_state.json: {e}"))?;
            let exists = parsed.is_some();
            let mut persisted = parsed.unwrap_or_default();
            persisted.sync_daily_spend_for_day(now);
            let spend = pearl_spend_for_state(dir, exists, &persisted, now);
            let has_key = !sess.locked && has_stored_pearl_api_key(dir);
            let door = format!("http://127.0.0.1:{port}");
            let tools =
                LocalToolDetector::detect_installed(home, &door, &format!("{door}/v1"), None, true);
            let n = human_plural(persisted.recent_receipts.len(), "receipt", "receipts");
            let mut ro = PearlLocalReadout {
                persisted,
                spend,
                has_api_key: has_key,
                readiness_state: String::new(),
                readiness_summary: String::new(),
                readiness_next_step: String::new(),
                blocker_count: 0,
                detected_tools: tools,
                state_file_exists: exists,
            };
            refresh_pearl_readiness(&mut ro, &sess, dir, now);
            Ok((
                ro,
                format!("Loaded Pearl durable spend & settings ({n} on disk)."),
            ))
        };
        self.run_local_load(
            WorkTabId::Pearl,
            "Pearl load failed",
            build,
            |t, s| {
                if let Some(ro) = s.loaded() {
                    t.local
                        .pearl_wb
                        .sync_cap_drafts_if_clean(&ro.persisted.profile);
                }
                t.local.pearl = s;
            },
            cx,
        );
    }

    pub(crate) fn set_pearl_residency(&mut self, res: PearlResidency, cx: &mut Cx) {
        let custom =
            if res == PearlResidency::EnterpriseCustom {
                let saved = self
                    .local
                    .pearl
                    .loaded()
                    .and_then(|state| state.persisted.profile.custom_base_url.as_deref());
                let input = self.filter_query.trim();
                let looks_url = input
                    .get(..7)
                    .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
                    || input
                        .get(..8)
                        .is_some_and(|p| p.eq_ignore_ascii_case("https://"));
                let raw = if looks_url {
                    input
                } else {
                    saved.unwrap_or_default()
                };
                match validate_custom_base_url(raw) {
                Ok(url) => Some(url),
                Err(error) => return self.fail(format!(
                    "Enterprise Custom URL rejected ({error}). Save one in Cloud → Pearl or \
                     enter a public https:// endpoint above first."
                ), cx),
            }
            } else {
                None
            };
        self.mutate_pearl_profile_and_sync(
            "Unlock Cloak before changing Pearl residency.",
            "Could not save Pearl residency",
            |profile| {
                profile.residency = res;
                if custom.is_some() {
                    profile.custom_base_url = custom;
                }
                format!("Persisted Pearl residency: {}.", res.label())
            },
            cx,
        );
    }

    pub(crate) fn toggle_pearl_via_tor(&mut self, cx: &mut Cx) {
        self.mutate_pearl_profile_and_sync(
            "Unlock Cloak before changing Pearl routing.",
            "Could not save Pearl Tor setting",
            |profile| {
                profile.via_tor = !profile.via_tor;
                let route = pick(profile.via_tor, "Tor SOCKS5", "Direct HTTPS");
                format!("Pearl transport saved: {route}.")
            },
            cx,
        );
    }

    pub(crate) fn clear_pearl_ui_receipts(&mut self, cx: &mut Cx) {
        let f = |dir: &Path| {
            let (count, _) = clear_pearl_receipts_preserving_spend(dir, chrono::Utc::now())?;
            Ok(format!(
                "Cleared {count} displayed Pearl receipt(s); durable UTC daily spend preserved."
            ))
        };
        self.mutate_pearl_and_reload(
            "Unlock Cloak before clearing displayed Pearl receipts.",
            "Could not clear Pearl receipts",
            f,
            cx,
        );
    }

    pub(crate) fn reset_pearl_session_spend(&mut self, cx: &mut Cx) {
        self.mutate_pearl_and_reload(
            "Unlock Cloak before resetting Pearl session spend.",
            "Could not reset Pearl session spend",
            |dir| {
                let s = pearl_reset_session_spend(dir, chrono::Utc::now());
                Ok(format!(
                    "Reset Pearl session spend (in-flight {}; durable UTC daily spend preserved).",
                    format_usd_micros(s.in_flight_reserved_micro_usd)
                ))
            },
            cx,
        );
    }

    #[cfg(any(debug_assertions, feature = "fixture-pilot"))]
    pub(crate) fn record_pearl_preview_usage(&mut self, micro_usd: u64, cx: &mut Cx) {
        let prof = self
            .local
            .pearl
            .loaded()
            .map(|p| p.persisted.profile.clone())
            .unwrap_or_default();
        let f = |dir: &Path| {
            let inp = PearlReceiptInput {
                endpoint_host: "inference.pearlresearch.ai",
                model_id: "pearl-dev-preview",
                estimated_micro_usd: Some(micro_usd),
                status: "preview_recorded",
                raw_summary: "Dev/fixture durable spend verification receipt",
                ..Default::default()
            };
            let mut rcpt = PearlUsageReceipt::new_redacted(&prof, inp);
            if let Some(h) = rcpt.expected_residency_host(prof.custom_base_url.as_deref()) {
                rcpt.endpoint_host = h;
            }
            record_pearl_receipt_durable(dir, rcpt, 0, chrono::Utc::now())?;
            Ok(format!(
                "Recorded {} into durable Pearl UTC daily spend ledger.",
                format_usd_micros(micro_usd)
            ))
        };
        let lk = "Unlock Cloak before recording Pearl preview usage.";
        self.mutate_pearl_and_reload(lk, "Could not persist Pearl preview usage", f, cx);
    }

    pub(crate) fn load_poidh_state(&mut self, cx: &mut Cx) {
        let build = |dir: &Path, _: &Path| {
            let pinning = check_non_symlink_file(dir, "poidh/pinning.seal")?
                .then(|| poidh_pinning_status(dir));
            let wallet =
                check_non_symlink_file(dir, "poidh/wallet.seal")?.then(|| poidh_wallet_status(dir));
            let mut ops: Vec<PoidhOpRecord> = read_json_or_default(dir, "poidh/ops.json", 4)?;
            let mut drafts: Vec<PoidhLocalDraft> =
                read_json_or_default(dir, "poidh/drafts.json", 1)?;
            ops.reverse();
            drafts.reverse();
            let on = human_plural(ops.len(), "op", "ops");
            let dn = human_plural(drafts.len(), "draft", "drafts");
            let ro = PoidhLocalReadout {
                registry: poidh_v3_contract_registry(),
                pinning,
                wallet,
                ops,
                drafts,
            };
            Ok((ro, format!("Loaded POIDH v3 local state ({on}, {dn}).")))
        };
        self.run_local_load(
            WorkTabId::Poidh,
            "POIDH local state error",
            build,
            |t, s| t.local.poidh = s,
            cx,
        );
    }

    pub(crate) fn check_poidh_input(&mut self, cx: &mut Cx) {
        let raw = self.filter_query.trim();
        if raw.is_empty() {
            return self.fail(
                "Enter a https://poidh.xyz/<net>/bounty/<id> link or proof URL above.",
                cx,
            );
        }
        const HTTPS: &str = "https://poidh.xyz/";
        const BARE: &str = "poidh.xyz/";
        let low = raw.to_ascii_lowercase();
        let is_link = [HTTPS, "http://poidh.xyz/", BARE]
            .iter()
            .any(|p| low.starts_with(p));
        let parsed = if is_link {
            let norm = if low.starts_with(HTTPS) {
                format!("{HTTPS}{}", &raw[HTTPS.len()..])
            } else if low.starts_with(BARE) {
                format!("{HTTPS}{}", &raw[BARE.len()..])
            } else {
                raw.to_owned()
            };
            PoidhCanonicalId::parse_link(&norm).map(|id| {
                let net = id.network.display_name();
                format!(
                    "Verified POIDH v3 link: {net} #{} (contract ID {}, {}).",
                    id.number, id.contract_id, id.contract_address
                )
            })
        } else {
            validate_proof_url(raw).map(|r| {
                let sep = pick(r.warnings.is_empty(), "", " ");
                format!(
                    "Proof URI valid ({}): {}{sep}{}",
                    r.scheme,
                    r.normalized_url,
                    r.warnings.join(" ")
                )
            })
        };
        match parsed.map_err(|e| e.to_string()) {
            Ok(m) => {
                self.local.poidh_note = Some((true, m.clone()));
                self.succeed(m, cx);
            }
            Err(e) => {
                self.local.poidh_note = Some((false, format!("Rejected: {e}")));
                self.fail(e, cx);
            }
        }
    }

    pub(crate) fn fetch_poidh_feed(&mut self, cx: &mut Cx) {
        let lk = "Unlock Cloak before fetching live POIDH bounties.";
        let Some(snap) = self.unlocked_visible_snap(lk, cx) else {
            return;
        };
        let policy = PoidhRpcPolicy {
            profile: snap.security_profile,
            offline: snap.offline_session_enforced,
            prefer_tor: self.local.poidh_via_tor,
            tor_socks_proxy: self.live_tor_proxy_uri(snap.tor_available),
            rpc_url_override: None,
            allow_loopback_rpc_for_test: false,
        };
        let eg = evaluate_poidh_egress(
            policy.profile,
            policy.offline,
            policy.prefer_tor,
            policy.tor_socks_proxy.as_deref(),
        );
        if !eg.allowed {
            let e = eg
                .reason
                .unwrap_or_else(|| "POIDH feed blocked by privacy posture.".into());
            return self.fail(e, cx);
        }
        let q = self.filter_query.trim();
        let filter = PoidhFeedFilter {
            query: (!q.is_empty()).then(|| q.into()),
            limit: Some(30),
            ..Default::default()
        };
        let work = async move {
            let value = fetch_poidh_bounties_feed(&filter, &policy)
                .await
                .map_err(|error| error.to_string())?;
            let count = human_plural(value.items.len(), "v3 bounty", "v3 bounties");
            Ok((value, format!("Loaded {count} from poidh.xyz.")))
        };
        let assign = |view: &mut Self, state| view.local.poidh_feed = state;
        let finish = Self::load_completion("POIDH feed failed", assign, |view, cx| {
            view.sync_tab_rows(WorkTabId::Poidh, cx)
        });
        self.spawn_private_cloud_fetch(
            &snap,
            "Loading live POIDH v3 bounties…",
            None,
            work,
            finish,
            cx,
        );
    }

    pub(crate) fn load_imd_state(&mut self, cx: &mut Cx) {
        let pol = self.imd_policy(self.session.read(cx));
        let build = move |dir: &Path, _: &Path| {
            let watchlist = read_json_or_default(dir, "imd/watchlist.json", 1)?;
            let cache: ImdCacheFile = read_json_or_default(dir, "imd/cache.json", 4)?;
            let journal = read_json_or_default(dir, "imd/journal.json", 4)?;
            let props: ImdProposalsFile = read_json_or_default(dir, "imd/proposals.json", 2)?;
            let wallet_seal_present = check_non_symlink_file(dir, "imd/wallet.seal")?;
            let q_dir = dir.join("imd/quarantine");
            let mut quarantined = Vec::new();
            if std::fs::symlink_metadata(&q_dir).is_ok() {
                reject_symlink_path(&q_dir).map_err(|e| format!("imd/quarantine: {e}"))?;
                if q_dir.is_dir()
                    && let Ok(rd) = std::fs::read_dir(&q_dir)
                {
                    for e in rd.flatten() {
                        if let Ok(m) = std::fs::symlink_metadata(e.path())
                            && (m.file_type().is_file() || m.file_type().is_dir())
                        {
                            quarantined
                                .push((e.file_name().to_string_lossy().into_owned(), m.len()));
                        }
                    }
                    quarantined.sort_by(|a, b| a.0.cmp(&b.0));
                    quarantined.truncate(64);
                }
            }
            let capabilities = pol.to_network_policy().capabilities(None, &[]);
            let cn = human_plural(cache.pages.len(), "cached route", "cached routes");
            let qn = quarantined.len();
            let ro = ImdLocalReadout {
                watchlist,
                cached_pages: cache.pages,
                journal,
                proposals: props.proposals,
                wallet_seal_present,
                quarantined_items: quarantined,
                capabilities,
            };
            Ok((
                ro,
                format!("Loaded IMD local cache ({cn}, {qn} quarantined)."),
            ))
        };
        self.run_local_load(
            WorkTabId::Imd,
            "IMD local state error",
            build,
            |t, st| t.local.imd = st,
            cx,
        );
    }

    pub(crate) fn check_imd_draft_disclosure(&mut self, cx: &mut Cx) {
        let brief = self.filter_query.trim();
        if brief.is_empty() {
            return self.fail(
                "Enter a short public IMD brief above to run local disclosure scan.",
                cx,
            );
        }
        match ImdController::check_draft_disclosure("report", brief, None, &[], &[]) {
            Ok(r) if r.disclosure_scan.passed => {
                let tok = end_truncate(&r.draft_check_token, 12);
                let v = format!(
                    "Disclosure check passed (token {tok}). {}",
                    r.boundary_notice
                );
                self.local.imd_note = Some((true, v.clone()));
                self.succeed(v, cx);
            }
            Ok(r) => {
                let n = r.disclosure_scan.findings.len();
                let v = format!("Disclosure check blocked {n} finding(s) — nothing sent.");
                self.local.imd_note = Some((false, v.clone()));
                self.fail(v, cx);
            }
            Err(e) => self.fail(e, cx),
        }
    }

    pub(crate) fn fetch_imd_public_route(&mut self, route: ImdRoute, cx: &mut Cx) {
        let lk = "Unlock Cloak before fetching live IMD swarm status.";
        let Some(snap) = self.unlocked_visible_snap(lk, cx) else {
            return;
        };
        let Some(dir) = self.data_dir() else {
            return self.fail("Profile data directory is unavailable.", cx);
        };
        let pol = self.imd_policy(&AppSession::from_snapshot(&snap));
        if let Err(e) = pol.to_network_policy().check_allowed() {
            return self.fail(e.to_string(), cx);
        }
        let g = self.fetch_token.generation.saturating_add(1);
        let r = self.fetch_token.revision.saturating_add(1);
        let req_id = format!("gpui-imd-{g}-{r}");
        let cid = req_id.clone();
        let msg = format!("Loading live IMD {} snapshot…", route.cache_key());
        let abort: CancelTask = Box::new(move || ImdController::cancel(&cid));
        let work = async move {
            let value = ImdController::inspect_or_cached(&dir, &route, &pol, Some(&req_id))
                .await
                .map_err(|error| error.to_string())?;
            let notice = format!("IMD synced: {}", value.summary);
            Ok((value, notice))
        };
        let assign = |view: &mut Self, state| view.local.imd_live = state;
        let finish = Self::load_completion("IMD live fetch failed", assign, Self::load_imd_state);
        self.spawn_private_cloud_fetch(&snap, msg, Some(abort), work, finish, cx);
    }

    pub(crate) fn load_malibu_state(&mut self, cx: &mut Cx) {
        let ctx = self.domain_mcp_ctx(self.session.read(cx), "cloak-desktop-work-malibu");
        let build = move |dir: &Path, home: &Path| {
            let call = |tool: &str| {
                dispatch_domain_mcp_tool_sync(dir, home, tool, &json!({}), &ctx)
                    .map_err(|(_, _, m)| m)
            };
            let desc = call("cloak_malibu_describe")?;
            let host = call("cloak_malibu_host_status")?;
            let j: MalibuHostJournal = read_json_or_default(dir, "malibu/journal.json", 2)?;
            let (eg, disc, lh) = (
                obj(&desc, "egress"),
                obj(&desc, "disclosures"),
                obj(&host, "localHost"),
            );
            let n = human_plural(j.proposals.len(), "host proposal", "host proposals");
            let ro = MalibuLocalReadout {
                api_base: text_or(&desc, "apiBase", "https://api.malibu.tech/v1"),
                default_model: text_or(&desc, "defaultModel", "glm-5.3-flash-uncensored"),
                egress_allowed: jb(eg, "allowed"),
                egress_reason: js(eg, "reason"),
                plaintext_boundary: text_or(disc, "plaintextBoundary", ""),
                verification_boundary: text_or(disc, "verificationBoundary", ""),
                app_attest_boundary: text_or(disc, "appAttestBoundary", ""),
                credits_notice: text_or(disc, "creditsNotice", ""),
                cli_present: jb(lh, "cliBinaryPresent"),
                launch_agent_present: jb(lh, "launchAgentPresent"),
                config_present: jb(lh, "configPresent"),
                install_manifest_present: jb(lh, "installManifestPresent"),
                last_cli_version: js(lh, "lastCliVersion"),
                last_pool_status: js(lh, "lastPoolStatus"),
                last_observed_at: js(lh, "lastObservedAt"),
                proposals: j.proposals,
            };
            Ok((
                ro,
                format!("Loaded Malibu client & local host status ({n})."),
            ))
        };
        self.run_local_load(
            WorkTabId::Malibu,
            "Malibu status error",
            build,
            |t, s| t.local.malibu = s,
            cx,
        );
        if !self.live_dots.slot.is_active() {
            let sess = self.session.read(cx).clone();
            self.refresh_live_daemon_dots(&sess, true, false, cx);
        }
    }

    pub(crate) fn antseed_project_key(&self) -> String {
        self.service
            .db_path()
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "default".into())
    }
    pub(crate) fn antseed_nav(&self) -> AntseedProjectNav {
        self.antseed_nav_by_project
            .get(&self.antseed_project_key())
            .cloned()
            .unwrap_or_default()
    }
    pub(crate) fn antseed_nav_mut(&mut self) -> &mut AntseedProjectNav {
        let k = self.antseed_project_key();
        self.antseed_nav_by_project.entry(k).or_default()
    }
    pub(crate) fn set_antseed_sub_tab(&mut self, tab: AntseedSubTab, w: &mut Window, cx: &mut Cx) {
        let q = {
            let n = self.antseed_nav_mut();
            n.active_sub_tab = tab;
            (tab == AntseedSubTab::Network).then(|| n.network_query.clone())
        };
        if let Some(q) = q {
            self.filter_query = q.clone();
            if let Some(inp) = &self.search_input {
                inp.update(cx, |s, cx| s.set_value(q, w, cx));
            }
        }
        cx.notify();
    }
    pub(crate) fn select_antseed_offer_for_use(
        &mut self,
        offer: AntseedOfferSelection,
        cx: &mut Cx,
    ) {
        let n = self.antseed_nav_mut();
        n.selected_offer = Some(offer);
        n.active_sub_tab = AntseedSubTab::Use;
        cx.notify();
    }
    pub(crate) fn browse_free_antseed_offers(&mut self, w: &mut Window, cx: &mut Cx) {
        self.antseed_nav_mut().free_only = true;
        self.set_antseed_sub_tab(AntseedSubTab::Network, w, cx);
    }
    pub(crate) fn open_local_models_from_antseed(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| {
                ws.open_local_models_with_return("Work → Antseed", "cloak://work/antseed", w, cx)
            });
        }
    }

    fn domain_mcp_ctx(&self, s: &AppSession, caller: &str) -> DomainMcpCallContext {
        let (tp, tu) = if s.tor_available {
            self.live_managed_tor_endpoint()
        } else {
            (None, None)
        };
        DomainMcpCallContext {
            caller_label: Some(caller.into()),
            is_remote: false,
            security_profile: Some(s.security_profile),
            offline_session_enforced: s.offline_session_enforced,
            require_tor: Some(s.security_profile == SecurityProfile::AnonCloud),
            tor_socks_port: tp,
            tor_socks_unix_path: tu,
            private_terms: Vec::new(),
            private_corpus: Vec::new(),
        }
    }
    fn antseed_mcp_ctx(&self, s: &AppSession) -> DomainMcpCallContext {
        let mut ctx = self.domain_mcp_ctx(s, "cloak-desktop-work-antseed");
        ctx.require_tor = Some(self.antseed_via_tor(s));
        ctx
    }

    pub(crate) fn antseed_via_tor(&self, s: &AppSession) -> bool {
        s.security_profile == SecurityProfile::AnonCloud || self.local.antseed_via_tor
    }

    pub(crate) fn antseed_market_allowed(&self, s: &AppSession) -> bool {
        !s.locked
            && !s.offline_session_enforced
            && s.security_profile != SecurityProfile::LocalOnly
            && (!self.antseed_via_tor(s) || s.tor_available)
    }

    pub(crate) fn refresh_antseed_market(&mut self, cx: &mut Cx) {
        let Some(dir) = self.data_dir() else {
            return self.fail("Profile data directory unavailable.", cx);
        };
        let s = self.session.read(cx);
        let via_tor = self.antseed_via_tor(s);
        let tor_proxy = self.live_tor_proxy_uri(via_tor && s.tor_available);
        let fixture = self.service.is_fixture_mode().then(|| cx.http_client());
        let work = async move {
            let tor = cloak_core::TorSocksResolver::new(tor_proxy);
            let feed = antseed_json(AntseedSource::Market(via_tor, tor, fixture)).await?;
            let cache = normalize_antscan_market(&feed, chrono::Utc::now().timestamp_millis())
                .ok_or("Antscan returned an invalid snapshot. Try refreshing later.")?;
            let bytes = cache.to_string().into_bytes();
            if bytes.len() as u64 > cloak_core::app_platform::DEFAULT_JOURNAL_MAX_BYTES {
                return Err("Antscan offers exceed the cache limit. Try refreshing later.");
            }
            Ok(bytes)
        };
        self.invalidate_in_flight();
        self.local.antseed_market_note = None;
        self.refresh_busy = spawn_guarded(
            self,
            cx,
            &self.service,
            (&self.in_flight_abort, None),
            |view, cx| {
                let s = view.session.read(cx);
                let token =
                    view.work_guard(view.fetch_token.generation, view.antseed_via_tor(s), cx)?;
                view.antseed_market_allowed(s).then_some(token)
            },
            work,
            move |view, result, cx| {
                let path = dir.join("antseed/market-cache.json");
                let saved = result.and_then(|bytes| {
                    reject_symlink_path(&path)
                        .and_then(|_| write_owner_only_atomically(&path, &bytes))
                        .map_err(|_| "Could not save Antscan offers. Check available disk space.")
                });
                let route = pick(via_tor, "Tor", "Direct HTTPS");
                view.local.antseed_market_note = Some(match saved {
                    Ok(()) => (true, format!("Antscan offers refreshed via {route}.")),
                    Err(reason) => (false, reason.into()),
                });
                view.refresh_busy = false;
                cx.notify();
            },
        );
        cx.notify();
    }

    pub(crate) fn probe_antseed_buyer(&mut self, cx: &mut Cx) {
        let Some(snap) = self.unlocked_visible_snap("Unlock to check the buyer.", cx) else {
            return;
        };
        self.local.antseed_cockpit.buyer_probe = LiveLoadState::NotLoaded;
        let finish = |view: &mut Self, outcome, _: &mut Cx| {
            view.notices.notice = None;
            view.local.antseed_cockpit.buyer_probe = LiveLoadState::Loaded(outcome);
        };
        self.spawn_private_cloud_fetch(
            &snap,
            "Checking local buyer…",
            None,
            probe_antseed_buyer_http(),
            finish,
            cx,
        );
    }

    pub(crate) fn execute_antseed_verifier_repair(&mut self, cx: &mut Cx) {
        let Some(pin) = self.local.antseed_confirming_repair.take() else {
            return;
        };
        let Some(snap) = self.unlocked_visible_snap("Unlock to repair the verifier.", cx) else {
            return;
        };
        let Some(dir) = self.data_dir() else {
            return self.fail("Profile data directory unavailable.", cx);
        };
        let home = self.user_home_dir(&dir);
        let handle = self.service.runtime_bridge().handle();
        let pin_for_note = pin.clone();
        let work = async move {
            handle
                .spawn_blocking(move || {
                    repair_antseed_verifier_pinned(None, &home, &pin, Duration::from_secs(120))
                })
                .await
                .map_err(|e| format!("Verifier repair task failed: {e}"))?
        };
        self.local.antseed_verifier_note = None;
        let finish = move |view: &mut Self,
                           result: Result<AntseedVerifierStatus, String>,
                           _: &mut Cx| {
            view.notices.notice = None;
            view.local.antseed_verifier_note = Some(match result {
                Ok(_) => (
                    true,
                    format!(
                        "Verified @antseed/antseed-verifier@{pin_for_note}. Restart buyer with verification required."
                    ),
                ),
                Err(error) => (false, error),
            });
        };
        self.spawn_private_cloud_fetch(&snap, "Repairing pinned verifier…", None, work, finish, cx);
    }

    pub(crate) fn darkbloom_mcp_ctx(&self, s: &AppSession) -> DomainMcpCallContext {
        self.domain_mcp_ctx(s, "cloak-desktop-work-darkbloom")
    }

    pub(crate) fn read_only_antseed_health(&self, s: &AppSession) -> AntseedHealthReadout {
        self.data_dir()
            .ok_or_else(|| "Profile data directory unavailable.".to_owned())
            .and_then(|dir| antseed_health(&dir, &self.antseed_mcp_ctx(s)))
            .unwrap_or_else(|error| AntseedHealthReadout {
                buyer_loopback_url: ANTSEED_LOOPBACK.into(),
                error: Some(error),
                ..Default::default()
            })
    }

    pub(crate) fn read_only_antseed_offers(
        &self,
        s: &AppSession,
        nav: &AntseedProjectNav,
        cx: &App,
    ) -> AntseedMarketReadout {
        let mode = self.break_ui_mode(cx);
        let mut out = AntseedMarketReadout::default();
        if mode != BreakUiMode::Normal {
            out.offers = antseed_preview_offers(mode);
            out.has_cache = true;
        } else if let Some(dir) = self.data_dir() {
            let args = json!({ "query": nav.network_query, "maxResults": 50 });
            let ctx = self.antseed_mcp_ctx(s);
            match dispatch_antseed_mcp_tool(&dir, "cloak_antseed_market_search", &args, &ctx) {
                Ok(value) => {
                    out.has_cache = vb(&value, &["cached", "hasMarketCache"]).unwrap_or(false);
                    out.updated_at = vs(&value, &["updatedAt"]);
                    if let Some(offers) = value.get("offers").and_then(Value::as_array) {
                        out.offers = offers.iter().enumerate().map(parse_antseed_offer).collect();
                    }
                }
                Err((_, _, message)) => out.error = Some(message),
            }
        }
        filter_and_sort_antseed_offers(&mut out.offers, nav);
        out
    }

    pub(crate) fn stage_antseed_owner_proposal(&mut self, act: &str, title: &str, cx: &mut Cx) {
        let summary = if act == "buyer_start" {
            let detail = self.antseed_nav().selected_offer.map_or_else(
                || "Default buyer loopback session".into(),
                |o| format!("Selected offer {} ({})", o.offer_id, o.model_id),
            );
            let flags = pick(
                self.local.antseed_require_verifier,
                " (--require-verifier)",
                "",
            );
            format!("cloak_antseed_propose_action (buyer_start{flags}) · {detail}")
        } else if act == "verifier_repair" {
            let pin = self
                .local
                .antseed_confirming_repair
                .as_deref()
                .unwrap_or("pinned");
            format!(
                "Reinstall pinned @antseed/antseed-verifier@{pin} with --ignore-scripts in ~/.antseed/plugins."
            )
        } else {
            format!("Request owner approval via cloak_antseed_propose_action ({act}).")
        };
        let id = format!("cloak_antseed_propose_action:{act}");
        let row = WorkItemRow {
            title: title.into(),
            subtitle: summary.clone(),
            identifier: id.clone(),
            status_label: "Pending Owner Approval".into(),
            chain_id: Some(8453),
            facet: "All".into(),
            proposal_operation_id: Some(id),
            detail_notes: vec![
                ("MCP Tool".into(), "cloak_antseed_propose_action".into()),
                ("Action".into(), act.into()),
                ("Summary".into(), summary),
            ],
            ..WorkItemRow::base(WorkTabId::Antseed, format!("antseed-proposal-{act}"))
        };
        self.open_proposal_for_row(&row, cx);
    }

    pub(crate) fn open_global_settings(
        &mut self,
        anchor: SettingsAnchor,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| ws.open_settings_at(anchor, w, cx));
        }
    }
}

fn pearl_spend_for_state(
    dir: &Path,
    exists: bool,
    persisted: &PearlPersistedState,
    now: chrono::DateTime<chrono::Utc>,
) -> PearlSpendSummary {
    if exists {
        pearl_active_spend_summary(dir, now)
    } else {
        PearlSpendSummary {
            utc_day: pearl_utc_day(now),
            daily_spend: persisted.daily_spend.clone(),
            ..Default::default()
        }
    }
}

fn refresh_pearl_readiness(
    ro: &mut PearlLocalReadout,
    s: &AppSession,
    dir: &Path,
    now: chrono::DateTime<chrono::Utc>,
) {
    let ctx = PearlMcpDispatchContext {
        data_dir: dir,
        security_profile: s.security_profile,
        has_api_key: ro.has_api_key,
        is_remote_lease: false,
        offline_session_enforced: s.offline_session_enforced,
        tor_running: s.tor_available,
    };
    let v = &evaluate_pearl_readiness(&ctx, &ro.persisted, now);
    ro.readiness_state = vs(v, &["state"]).unwrap_or_else(|| "unknown".into());
    ro.readiness_summary =
        vs(v, &["summary"]).unwrap_or_else(|| "Pearl readiness evaluated.".into());
    ro.readiness_next_step = vs(v, &["nextStep"]).unwrap_or_default();
    ro.blocker_count = v
        .get("blockers")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
}

enum AntseedSource {
    Market(
        bool,
        cloak_core::TorSocksResolver,
        Option<Arc<dyn http_client::HttpClient>>,
    ),
}

async fn antseed_json(source: AntseedSource) -> Result<Value, &'static str> {
    let AntseedSource::Market(via_tor, tor, fixture) = source;
    let start = "Start Tor in Settings.";
    let timeout = Duration::from_secs(20);
    let error = "Antscan unavailable. Try refreshing later.";
    let client = tor.build_http_client(via_tor, timeout, None, start, |_| start, |_| error)?;
    let url = "https://antscan.co/api/marketplace?limit=5000";
    let request = client.get(url);
    let limit = 8 * 1024 * 1024;
    let mut resp = if let Some(client) = fixture {
        use smol::io::AsyncReadExt as _;
        let built = request.build().map_err(|_| error)?;
        let request = http_client::Request::try_from(built).map_err(|_| error)?;
        let reply = client
            .send(request.map(|_| Default::default()))
            .await
            .map_err(|_| error)?;
        let (parts, body) = reply.into_parts();
        let mut bytes = Vec::new();
        body.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| error)?;
        http_client::Response::from_parts(parts, bytes).into()
    } else {
        request.send().await.map_err(|_| error)?
    };
    if !resp.status().is_success() || resp.content_length().is_some_and(|n| n > limit as u64) {
        return Err(error);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| error)? {
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err("Response too large. Try again later.");
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Unreadable response. Try again later.")
}

fn normalize_antscan_market(feed: &Value, now_ms: i64) -> Option<Value> {
    let updated = feed["updatedAt"].as_i64()?;
    if feed["status"] != "live" || !(1..=now_ms.saturating_add(300_000)).contains(&updated) {
        return None;
    }
    let offerings = feed["offerings"].as_array()?;
    let sellers = feed["sellers"].as_array().into_iter().flatten();
    let flagged: BTreeSet<_> = sellers
        .filter(|s| s["trust"]["washFlagged"] == true)
        .filter_map(|s| vs(s, &["address"]).map(|a| a.to_ascii_lowercase()))
        .collect();
    let mut offers = Vec::new();
    for v in offerings.iter().filter(|v| v.is_object()).take(250) {
        let o = parse_antseed_offer((offers.len(), v));
        let wash =
            vs(v, &["sellerAddress"]).is_some_and(|a| flagged.contains(&a.to_ascii_lowercase()));
        let spare = vu(v, &["currentLoad"])
            .zip(vu(v, &["maxConcurrency"]))
            .map(|(load, max)| load < max);
        offers.push(json!({
            "id": o.offer_id, "service": o.model_id, "displayName": o.label,
            "sellerName": o.provider_id, "provider": v["provider"], "route": o.route,
            "inputUsdPerMillion": v["inputUsdPerMillion"], "outputUsdPerMillion": v["outputUsdPerMillion"],
            "isFree": o.is_free && v["cachedInputUsdPerMillion"].as_f64().unwrap_or(0.0) == 0.0,
            "hasPricedUnits": v["hasPricedUnits"], "spareCapacity": spare.or(o.spare_capacity),
            "categories": v["categories"], "protocols": v["protocols"], "washFlagged": wash,
            "lastSeenAtMs": v["lastSeenAtMs"], "reputationScore": v["sellerOnChainReputationScore"],
        }));
    }
    Some(json!({"updatedAt": updated, "status": "live", "offers": offers}))
}

fn usd_per_million_to_micros(val: &Value, key: &str) -> Option<u64> {
    let scaled = (val.get(key)?.as_f64()? * 1_000_000.0).round();
    if !scaled.is_finite() || scaled < 0.0 {
        return None;
    }
    format!("{scaled:.0}")
        .parse::<u64>()
        .ok()
        .or(Some(u64::MAX))
}

fn parse_antseed_offer((ix, val): (usize, &Value)) -> AntseedOfferSelection {
    let in_u = usd_per_million_to_micros(val, "inputUsdPerMillion");
    let out_u = usd_per_million_to_micros(val, "outputUsdPerMillion");
    let f_free = vb(val, &["isFree"]);
    let (price_micro_usd, is_free, price_label) = if vb(val, &["hasPricedUnits"]) == Some(true) {
        (u64::MAX, false, "Unit pricing".into())
    } else if in_u.is_some() || out_u.is_some() {
        let (im, om) = (in_u.unwrap_or(0), out_u.unwrap_or(0));
        if im == 0 && om == 0 && f_free != Some(false) {
            (0, true, "Free ($0.00)".into())
        } else {
            let usd = |price| {
                let mut label = format_usd_micros(price);
                if (100..10_000).contains(&price) && label.ends_with('0') {
                    label.pop();
                }
                label
            };
            let label = format!("{} / {} per 1M", usd(im), usd(om));
            (im.saturating_add(om), false, label)
        }
    } else {
        (u64::MAX, false, "Price unavailable".into())
    };
    let pks = &[
        "sellerName",
        "peerId",
        "sellerAddress",
        "providerId",
        "provider",
    ];
    let provider_id = vs(val, pks).unwrap_or_else(|| "antseed-peer".into());
    let model_id =
        vs(val, &["service", "modelId", "model"]).unwrap_or_else(|| "unknown-model".into());
    let offer_id = vs(val, &["offerId", "id"])
        .unwrap_or_else(|| format!("{provider_id}:{model_id}:{}", ix + 1));
    let label = vs(val, &["serviceDisplayName", "label", "name", "displayName"])
        .unwrap_or_else(|| model_id.clone());
    let latency_ms = vu(val, &["latencyMs"])
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    AntseedOfferSelection {
        route: vs(val, &["route"]).or_else(|| {
            let peer = vs(val, &["peerId"])?;
            Some(format!("{peer}@{}", vs(val, &["service"])?))
        }),
        spare_capacity: vb(val, &["spareCapacity"]),
        offer_id,
        provider_id,
        model_id,
        label,
        price_label,
        price_micro_usd,
        latency_ms,
        is_free,
    }
}

#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
fn antseed_preview_offers(_: BreakUiMode) -> Vec<AntseedOfferSelection> {
    Vec::new()
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
fn antseed_preview_offers(mode: BreakUiMode) -> Vec<AntseedOfferSelection> {
    if mode == BreakUiMode::Empty {
        return Vec::new();
    }
    const BASE: &[&str] = &[
        "ant-free-01|peer12D3KooWFree@colony|qwen3-8b-q4|Community Free Relay|Free ($0.00)|0|95|1",
        "ant-paid-02|peer12D3KooWFast@inference|deepseek-r1-70b|Low-Latency P2P Peer|$0.18|180000|42|0",
    ];
    const WORST: &[&str] = &[concat!(
        "ant-worst-03|peer12D3KooWVeryLongUnbreakableIdentifier0123456789@service|",
        "nemotron-ultra-253b-fp8|Oversized Preview Offer Label For Narrow Viewport Wrapping|$1.25|1250000|210|0"
    )];
    let mk = |p: &[&str]| AntseedOfferSelection {
        route: None,
        spare_capacity: None,
        offer_id: p[0].into(),
        provider_id: p[1].into(),
        model_id: p[2].into(),
        label: p[3].into(),
        price_label: p[4].into(),
        price_micro_usd: p[5].parse().unwrap_or(0),
        latency_ms: p[6].parse().unwrap_or(0),
        is_free: p[7] == "1",
    };
    let mut out = pipe_parse(BASE, 8, mk);
    if mode == BreakUiMode::WorstCase {
        out.extend(pipe_parse(WORST, 8, mk));
    }
    out
}

fn filter_and_sort_antseed_offers(
    offers: &mut Vec<AntseedOfferSelection>,
    nav: &AntseedProjectNav,
) {
    let q = nav.network_query.trim().to_ascii_lowercase();
    offers.retain(|o| {
        let fields = [&o.offer_id, &o.provider_id, &o.model_id, &o.label];
        let mut terms = fields.into_iter().chain(&o.route);
        (!nav.free_only || o.is_free)
            && (q.is_empty() || terms.any(|f| f.to_ascii_lowercase().contains(&q)))
    });
    offers.sort_by(|left, right| {
        match nav.sort {
            AntseedOfferSort::Price => {
                (!left.is_free, left.price_micro_usd).cmp(&(!right.is_free, right.price_micro_usd))
            }
            AntseedOfferSort::Latency => left.latency_ms.cmp(&right.latency_ms),
            AntseedOfferSort::Name => left.label.cmp(&right.label),
        }
        .then_with(|| left.offer_id.cmp(&right.offer_id))
    });
}

#[cfg(test)]
mod antseed_tests {
    use super::{
        AntseedOfferSelection, AntseedProjectNav, filter_and_sort_antseed_offers,
        normalize_antscan_market, parse_antseed_offer,
    };
    use serde_json::json;

    fn offers() -> Vec<AntseedOfferSelection> {
        [
            json!({"inputUsdPerMillion": 0, "outputUsdPerMillion": 0, "hasPricedUnits": true}),
            json!({"inputUsdPerMillion": 0.001, "outputUsdPerMillion": 0, "hasPricedUnits": false}),
            json!({"inputUsdPerMillion": 0, "outputUsdPerMillion": 0, "hasPricedUnits": false}),
            json!({}),
        ]
        .iter()
        .enumerate()
        .map(parse_antseed_offer)
        .collect()
    }

    #[test]
    fn token_prices_distinguish_free_from_unit_and_missing_prices() {
        let expected = [
            ("Unit pricing", false, u64::MAX),
            ("$0.001 / $0.00 per 1M", false, 1000),
            ("Free ($0.00)", true, 0),
            ("Price unavailable", false, u64::MAX),
        ];
        for (o, price) in offers().iter().zip(expected) {
            assert_eq!(
                (o.price_label.as_str(), o.is_free, o.price_micro_usd),
                price
            );
        }
        let paid = json!({"inputUsdPerMillion": 0, "isFree": false});
        assert!(!parse_antseed_offer((0, &paid)).is_free);
        let neg = json!({"inputUsdPerMillion": -1.0});
        assert_eq!(parse_antseed_offer((0, &neg)).price_micro_usd, u64::MAX);
    }

    #[test]
    fn free_offers_come_first_and_filter_excludes_unknown_prices() {
        let mut rows = offers();
        let mut nav = AntseedProjectNav::default();
        filter_and_sort_antseed_offers(&mut rows, &nav);
        let prices: Vec<_> = rows.iter().map(|o| o.price_micro_usd).collect();
        assert_eq!(prices, [0, 1000, u64::MAX, u64::MAX]);
        nav.free_only = true;
        filter_and_sort_antseed_offers(&mut rows, &nav);
        assert_eq!(rows, [offers()[2].clone()]);
    }

    #[test]
    fn live_market_normalizes_routes_capacity_and_tolerates_bad_sellers() {
        let offer = json!({
            "peerId": "p", "service": "m", "sellerAddress": "ABC",
            "currentLoad": 1, "maxConcurrency": 2, "inputUsdPerMillion": 0, "outputUsdPerMillion": 0,
            "lastSeenAtMs": 42, "sellerOnChainReputationScore": 9.5
        });
        let mut feed = json!({"status": "live", "updatedAt": 1, "offerings": vec![offer; 251]});
        for sellers in [
            json!({}),
            json!([null, {"address": 4, "trust": {"washFlagged": true}}]),
        ] {
            feed["sellers"] = sellers;
            let cache = normalize_antscan_market(&feed, 1).unwrap();
            assert_eq!(cache["offers"].as_array().unwrap().len(), 250);
            assert_eq!(cache["offers"][0]["lastSeenAtMs"], 42);
            assert_eq!(cache["offers"][0]["reputationScore"], 9.5);
            let row = parse_antseed_offer((0, &cache["offers"][0]));
            assert_eq!(row.route.as_deref(), Some("p@m"));
            assert_eq!(row.spare_capacity, Some(true));
            assert!(row.is_free);
        }
        feed["sellers"] = json!([{"address": "abc", "trust": {"washFlagged": true}}]);
        assert_eq!(
            normalize_antscan_market(&feed, 1).unwrap()["offers"][0]["washFlagged"],
            true
        );
    }

    #[test]
    fn rejects_invalid_market_snapshots() {
        for (key, value) in [
            ("status", json!("stale")),
            ("updatedAt", json!(0)),
            ("updatedAt", json!(300_002)),
            ("offerings", json!({})),
        ] {
            let mut feed = json!({"status": "live", "updatedAt": 1, "offerings": []});
            feed[key] = value;
            assert!(normalize_antscan_market(&feed, 1).is_none());
        }
    }
}
