//! Shared deep module for Cloak Work → IMD (PR 1–2A: macOS-first shared Rust core).
//! PR 2B (`feat/imd-pr2b-mcp-cache`) layers persistent offline cache, deliverable
//! quarantine, and `cloak_imd_*` MCP tools cleanly on top of this module.

pub mod client;
pub mod eip712;
pub mod journal;
pub mod mcp;
pub mod models;
pub mod paid_flow;
pub mod wallet;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::imd::client::{
    ImdClientError, ImdHttpTransport, ImdNetworkPolicy, ReqwestImdTransport, cancel_imd_request,
    fetch_imd_route, register_imd_request,
};
use crate::imd::eip712::IMD_CANONICAL_PAY_TO;
use crate::imd::journal::{ImdOperationJournal, OrderPaymentTrack};
use crate::imd::models::{
    IMD_EXPLORER_BASE_URL, ImdCapabilityMatrix, ImdPageView, ImdRoute, ImdWatchEntry,
    normalize_evm_address, parse_imd_lookup,
};
use crate::imd::paid_flow::ImdProposalStore;
use crate::imd::wallet::ImdWalletCustody;
use crate::security_profile::SecurityProfile;
use crate::storage::{
    SecretStore, quarantine_corrupt_file, remove_file_if_exists, with_file_lock,
    write_json_pretty_atomically,
};
use crate::taskmarket::{ArtifactLeakScan, scan_for_disclosure, sha256_hex_bytes};

pub use mcp::{
    ImdMcpContext, REMOTE_MCP_IMD_PROPOSE_TOOLS, REMOTE_MCP_IMD_READ_TOOLS, dispatch_imd_mcp_tool,
    imd_mcp_tool_definitions,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdPolicyInput {
    pub security_profile: SecurityProfile,
    #[serde(default)]
    pub offline_session_enforced: bool,
    #[serde(default = "default_true")]
    pub via_tor: bool,
    #[serde(default)]
    pub tor_socks_proxy: Option<String>,
}

fn default_true() -> bool { true }

impl ImdPolicyInput {
    pub fn to_network_policy(&self) -> ImdNetworkPolicy {
        ImdNetworkPolicy {
            profile: self.security_profile,
            offline: self.offline_session_enforced,
            via_tor: self.via_tor,
            tor_ready: self.tor_socks_proxy.as_deref().map(str::trim).is_some_and(|s| !s.is_empty()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedImdSnapshot {
    pub route: ImdRoute,
    pub page: ImdPageView,
    pub previous_summary: Option<String>,
    pub received_at: String,
    pub as_of: String,
    pub version_commit: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedImdCache {
    pages: BTreeMap<String, CachedImdSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdWorkspaceState {
    pub watched_count: usize,
    pub capabilities: ImdCapabilityMatrix,
    pub watchlist: Vec<ImdWatchEntry>,
    pub cached_routes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdInspectReply {
    pub route: ImdRoute,
    pub page: ImdPageView,
    pub summary: String,
    pub previous_summary: Option<String>,
    pub received_at: String,
    pub as_of: String,
    pub from_cache: bool,
    pub version_protocol: u64,
    pub version_commit: Option<String>,
    pub capabilities: ImdCapabilityMatrix,
    pub safe_chat_draft_fresh: String,
    pub safe_chat_draft_stale: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdActionGraphNode {
    pub action: String,
    pub status: String,
    pub reason: String,
    pub next_step: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_tool: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdActionGraph {
    pub network_ready: bool,
    pub local_wallet_configured: bool,
    pub wallet_corrupted: bool,
    pub spend_policy_configured: bool,
    pub journal_corrupted: bool,
    pub watched_wallets_count: usize,
    pub watched_seats_count: usize,
    pub pending_proposal_count: usize,
    pub uncertain_order_count: usize,
    pub canonical_pay_to: String,
    pub ownership_boundary: String,
    pub actions: Vec<ImdActionGraphNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdDraftCheckReply {
    pub output_kind: String,
    pub draft_check_token: String,
    pub disclosure_scan: ArtifactLeakScan,
    pub browser_handoff_url: String,
    pub public_source_url: Option<String>,
    pub boundary_notice: String,
}

pub(crate) fn validate_imd_source_url(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(u) = raw.map(str::trim).filter(|s| !s.is_empty()) else { return Ok(None); };
    let parsed = reqwest::Url::parse(u).map_err(|_| "Public source URL must be a valid https:// URL.".to_string())?;
    if parsed.scheme() != "https" || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Public source URL must be https:// without credentials.".into());
    }
    Ok(Some(parsed.to_string()))
}

fn read_json_recover<T: DeserializeOwned + Default>(path: &Path, backup_stem: Option<&str>) -> T {
    let Ok(bytes) = std::fs::read(path) else { return T::default(); };
    serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        if let Some(stem) = backup_stem { let _ = quarantine_corrupt_file(path, &bytes, stem); }
        let _ = remove_file_if_exists(path);
        T::default()
    })
}

fn ag_node(
    action: &str,
    status: &str,
    reason: impl Into<String>,
    next_step: impl Into<String>,
    mcp_tool: Option<&str>,
) -> ImdActionGraphNode {
    ImdActionGraphNode {
        action: action.into(), status: status.into(), reason: reason.into(),
        next_step: next_step.into(), mcp_tool: mcp_tool.map(str::to_string),
    }
}

fn plural(n: usize, sing: &'static str, plur: &'static str) -> &'static str { if n == 1 { sing } else { plur } }

pub struct ImdController;

impl ImdController {
    fn watchlist_path(data_dir: &Path) -> PathBuf { data_dir.join("imd").join("watchlist.json") }
    fn cache_path(data_dir: &Path) -> PathBuf { data_dir.join("imd").join("cache.json") }

    fn upsert_cache_entry(data_dir: &Path, mut snap: CachedImdSnapshot) -> Option<String> {
        let (path, key) = (Self::cache_path(data_dir), snap.route.cache_key());
        with_file_lock::<Option<String>, std::io::Error>(&path, || {
            let mut cache: PersistedImdCache = read_json_recover(&path, None);
            let prev = cache.pages.get(&key).map(|c| c.page.summary.clone()).filter(|p| p != &snap.page.summary);
            snap.previous_summary = prev.clone();
            cache.pages.insert(key, snap);
            while cache.pages.len() > 64 { cache.pages.pop_first(); }
            write_json_pretty_atomically(&path, &cache)?;
            Ok(prev)
        }).unwrap_or(None)
    }

    pub fn load_watchlist(data_dir: &Path) -> Vec<ImdWatchEntry> {
        read_json_recover(&Self::watchlist_path(data_dir), Some("watchlist"))
    }

    fn update_watchlist(
        data_dir: &Path,
        mutate: impl FnOnce(&mut Vec<ImdWatchEntry>),
    ) -> Result<Vec<ImdWatchEntry>, String> {
        let path = Self::watchlist_path(data_dir);
        with_file_lock::<Vec<ImdWatchEntry>, std::io::Error>(&path, || {
            let mut list: Vec<ImdWatchEntry> = read_json_recover(&path, Some("watchlist"));
            mutate(&mut list);
            write_json_pretty_atomically(&path, &list)?;
            Ok(list)
        }).map_err(|e| format!("failed to persist IMD watchlist: {e}"))
    }

    pub fn load_state(data_dir: &Path, policy: &ImdPolicyInput) -> ImdWorkspaceState {
        let watchlist = Self::load_watchlist(data_dir);
        let cache: PersistedImdCache = read_json_recover(&Self::cache_path(data_dir), None);
        ImdWorkspaceState {
            watched_count: watchlist.len(),
            capabilities: policy.to_network_policy().capabilities(None, &[]),
            watchlist,
            cached_routes: cache.pages.keys().cloned().collect(),
        }
    }

    /// Adds one or more external `0x` wallets and/or numeric `#seat` IDs to the public watchlist.
    pub fn add_watch_target(data_dir: &Path, raw_input: &str, label: Option<&str>) -> Result<Vec<ImdWatchEntry>, String> {
        let tokens: Vec<&str> = raw_input
            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .map(str::trim).filter(|s| !s.is_empty()).collect();
        if tokens.is_empty() || tokens.len() > 50 {
            return Err("Enter 1 to 50 valid 0x Ethereum addresses or numeric IMD seat IDs.".into());
        }
        let mut parsed: Vec<(String, String)> = Vec::with_capacity(tokens.len());
        for tok in tokens {
            let entry = if let Some(addr) = normalize_evm_address(tok) {
                ("wallet".to_string(), addr)
            } else if let Some(ImdRoute::Worker(seat)) = parse_imd_lookup(tok) {
                ("seat".to_string(), seat.to_string())
            } else {
                return Err("Enter valid 0x Ethereum addresses or numeric IMD seat IDs (e.g. 0x…, #17).".into());
            };
            if !parsed.contains(&entry) { parsed.push(entry); }
        }
        let clean_label = label.map(str::trim).filter(|s| !s.is_empty()).map(|s| s.chars().take(64).collect::<String>());
        let now_rfc = Utc::now().to_rfc3339();
        Self::update_watchlist(data_dir, |list| {
            for (kind, value) in parsed.into_iter().rev() {
                if let Some(ex) = list.iter_mut().find(|e| e.kind == kind && e.value.eq_ignore_ascii_case(&value)) {
                    if clean_label.is_some() { ex.label = clean_label.clone(); }
                } else {
                    list.insert(0, ImdWatchEntry { kind, value, label: clean_label.clone(), added_at: now_rfc.clone() });
                }
            }
            list.truncate(100);
        })
    }

    /// Computes a deterministic, Remote-MCP-safe action graph (zero keys, addresses, or tx hashes).
    pub fn build_action_graph(data_dir: &Path, policy: &ImdPolicyInput) -> ImdActionGraph {
        let net_block = policy.to_network_policy().check_allowed().err().map(|e| e.to_string());
        let network_ready = net_block.is_none();
        let watchlist = Self::load_watchlist(data_dir);
        let watched_wallets_count = watchlist.iter().filter(|w| w.kind == "wallet").count();
        let watched_seats_count = watchlist.iter().filter(|w| w.kind == "seat").count();
        let store = SecretStore::new(data_dir);
        let (local_wallet_configured, wallet_corrupted) = match ImdWalletCustody::wallet_status(data_dir, &store) {
            Ok(ws) => (ws.configured, false),
            Err(_) => (false, true),
        };
        let (spend_policy_configured, uncertain_order_count, journal_corrupted) = match ImdOperationJournal::load_state(data_dir) {
            Ok(st) => (
                !st.policy.allowed_recipients.is_empty() && !st.policy.rules.is_empty(),
                st.entries.iter().filter(|e| matches!(
                    e.payment_track, OrderPaymentTrack::SignedPending | OrderPaymentTrack::Uncertain { .. }
                )).count(),
                false,
            ),
            Err(_) => (false, 0, true),
        };
        let pending_proposal_count = ImdProposalStore::pending_count(data_dir).unwrap_or(0);
        let net_status = if network_ready { "ready" } else { "cachedOnly" };

        let (watch_st, watch_reason, watch_next) = if watched_wallets_count == 0 && watched_seats_count == 0 {
            (
                "needsSetup",
                "No external wallets or Seat NFT IDs are watched yet.".into(),
                "Add a public 0x wallet, one or more #seat IDs, or both in Work → IMD (zero keys needed).".into(),
            )
        } else {
            (
                net_status,
                format!(
                    "Watching {watched_wallets_count} {} and {watched_seats_count} {} with zero keys.",
                    plural(watched_wallets_count, "wallet", "wallets"), plural(watched_seats_count, "Seat NFT", "Seat NFTs"),
                ),
                if network_ready {
                    "Inspect watched wallets or individual Seat NFTs for live standing and work.".into()
                } else {
                    net_block.clone().unwrap_or_else(|| "Cached snapshots available offline.".into())
                },
            )
        };
        let watch_node = ag_node("watch_portfolio", watch_st, watch_reason, watch_next, Some("cloak_imd_get_worker"));

        let swarm_node = ag_node(
            "inspect_public_swarm", net_status,
            net_block.clone().unwrap_or_else(|| "Public IMD swarm, seats, jobs, and goals are reachable.".into()),
            if network_ready {
                "Inspect swarm workers or activity via cloak_imd_list_workers / cloak_imd_list_activity."
            } else {
                "Cached snapshots remain readable; enable All modes (+ Tor if required) for live updates."
            },
            Some("cloak_imd_list_workers"),
        );

        let propose_node = ag_node(
            "draft_and_propose_request", "ready",
            "Local leak checking and request proposals work offline without a wallet or Seat NFT.",
            concat!(
                "Use cloak_imd_draft_request to check a brief or cloak_imd_propose_request ",
                "to stage a request for human Touch ID review."
            ),
            Some("cloak_imd_propose_request"),
        );

        let (pay_st, pay_reason, pay_next, pay_tool) = if wallet_corrupted || journal_corrupted {
            (
                "blocked",
                "Local IMD wallet or payment journal could not be read safely.".into(),
                "Unlock Keychain or restore your backup in Wallet Recovery (.cloakvault) before paying.",
                None,
            )
        } else if !local_wallet_configured {
            (
                "needsSetup",
                "No dedicated local IMD requester wallet exists yet (no Seat NFT required to hire).".into(),
                concat!(
                    "Human step: create a dedicated IMD Ethereum wallet in Work → IMD → Wallet & Settings, ",
                    "fund with Mainnet IMD + ETH gas, and set spend caps."
                ),
                None,
            )
        } else if uncertain_order_count > 0 {
            (
                "blocked",
                format!(
                    "{uncertain_order_count} pending or uncertain IMD {} need reconciliation before retrying.",
                    plural(uncertain_order_count, "payment", "payments"),
                ),
                "Reconcile the pending operation in Activity → Mine or via local cloak_imd_reconcile_order.",
                Some("cloak_imd_reconcile_order"),
            )
        } else if !spend_policy_configured {
            (
                "needsSetup",
                "Local IMD wallet exists, but spend caps and trusted treasury recipient are not set yet.".into(),
                concat!(
                    "Human step: save spend caps and allow IMD's verified Mainnet treasury ",
                    "in Work → IMD → Wallet & Settings (or inline in Request)."
                ),
                None,
            )
        } else if !network_ready {
            (
                "blocked",
                net_block.unwrap_or_else(|| "Outbound IMD network access is paused.".into()),
                "Enable All modes with Offline Session off (and start Tor if required) to quote and pay.",
                None,
            )
        } else {
            (
                "ready",
                concat!(
                    "Dedicated requester wallet and spend caps are configured for human Touch ID checkout ",
                    "(verify Mainnet IMD, ETH gas, and Permit2 allowance before paying)."
                ).into(),
                concat!(
                    "Stage a proposal via cloak_imd_propose_request, or let the human quote ",
                    "and approve with Touch ID in Work → IMD → Request."
                ),
                Some("cloak_imd_propose_request"),
            )
        };
        let pay_node = ag_node("human_paid_checkout", pay_st, pay_reason, pay_next, pay_tool);

        let owner_node = ag_node(
            "owner_seat_controls", "externalOnly",
            concat!(
                "Seat NFTs stay in your external wallet; Cloak never imports NFT private keys, ",
                "and owner pause/unlink waits on IMD third-party app-links."
            ),
            "Watch your external wallet or Seat #IDs in Cloak and manage owner actions on explorer.imd.fun.",
            None,
        );

        ImdActionGraph {
            network_ready, local_wallet_configured, wallet_corrupted, spend_policy_configured, journal_corrupted,
            watched_wallets_count, watched_seats_count, pending_proposal_count, uncertain_order_count,
            canonical_pay_to: IMD_CANONICAL_PAY_TO.into(),
            ownership_boundary: concat!(
                "Hiring the IMD swarm never requires owning a Seat NFT. Keep Seat NFTs on your ",
                "external wallet and add that 0x address or specific #seat IDs to Cloak's public watchlist."
            ).into(),
            actions: vec![watch_node, swarm_node, propose_node, pay_node, owner_node],
        }
    }

    pub fn remove_watch_target(data_dir: &Path, kind: &str, value: &str) -> Result<Vec<ImdWatchEntry>, String> {
        Self::update_watchlist(data_dir, |list| {
            list.retain(|e| !(e.kind == kind && e.value.eq_ignore_ascii_case(value)));
        })
    }

    pub fn cancel(request_id: &str) { cancel_imd_request(request_id); }

    fn build_reply(
        snap: CachedImdSnapshot,
        from_cache: bool,
        version_protocol: u64,
        capabilities: ImdCapabilityMatrix,
    ) -> ImdInspectReply {
        let prev = snap.previous_summary.as_deref();
        let safe_stale = snap.page.safe_chat_draft(&snap.route, &snap.as_of, true, prev);
        let safe_fresh = if from_cache {
            safe_stale.clone()
        } else {
            snap.page.safe_chat_draft(&snap.route, &snap.as_of, false, prev)
        };
        let summary = snap.page.summary.clone();
        ImdInspectReply {
            route: snap.route, page: snap.page, summary, previous_summary: snap.previous_summary,
            received_at: snap.received_at, as_of: snap.as_of, from_cache, version_protocol,
            version_commit: snap.version_commit, capabilities,
            safe_chat_draft_fresh: safe_fresh, safe_chat_draft_stale: safe_stale,
        }
    }

    pub async fn inspect_with_transport<F: Fn() -> ImdNetworkPolicy + Send + Sync>(
        data_dir: &Path,
        route: &ImdRoute,
        policy: &ImdPolicyInput,
        transport: &dyn ImdHttpTransport,
        live_policy: F,
        request_id: Option<&str>,
    ) -> Result<ImdInspectReply, ImdClientError> {
        let net = policy.to_network_policy();
        let (rx, _guard) = register_imd_request(request_id)?;
        let fetched = tokio::select! {
            _ = rx => return Err(ImdClientError::Cancelled),
            res = fetch_imd_route(transport, route, &net, live_policy, Utc::now()) => res?,
        };
        let mut snap = CachedImdSnapshot {
            route: route.clone(), page: fetched.page, previous_summary: None,
            received_at: fetched.received_at, as_of: fetched.as_of, version_commit: fetched.version_commit,
        };
        snap.previous_summary = Self::upsert_cache_entry(data_dir, snap.clone());
        Ok(Self::build_reply(snap, false, fetched.protocol_version, fetched.capabilities))
    }

    pub async fn inspect_or_cached(
        data_dir: &Path,
        route: &ImdRoute,
        policy: &ImdPolicyInput,
        request_id: Option<&str>,
    ) -> Result<ImdInspectReply, ImdClientError> {
        let live_net = policy.to_network_policy();
        Self::inspect_or_cached_live(data_dir, route, policy, move || live_net.clone(), request_id).await
    }

    pub async fn inspect_or_cached_live<F: Fn() -> ImdNetworkPolicy + Send + Sync>(
        data_dir: &Path,
        route: &ImdRoute,
        policy: &ImdPolicyInput,
        live_policy: F,
        request_id: Option<&str>,
    ) -> Result<ImdInspectReply, ImdClientError> {
        let net = policy.to_network_policy();
        if let Err(err) = net.check_allowed() {
            let mut cache: PersistedImdCache = read_json_recover(&Self::cache_path(data_dir), None);
            if let Some(c) = cache.pages.remove(&route.cache_key())
                && c.route == *route && !c.page.summary.trim().is_empty()
            {
                return Ok(Self::build_reply(c, true, 1, net.capabilities(Some(1), &[])));
            }
            return Err(err);
        }
        let transport = ReqwestImdTransport::new(net.via_tor, policy.tor_socks_proxy.clone())?;
        Self::inspect_with_transport(data_dir, route, policy, &transport, live_policy, request_id).await
    }

    pub fn check_draft_disclosure(
        output_kind: &str,
        brief: &str,
        public_source_url: Option<&str>,
        private_terms: &[String],
        private_corpus: &[(String, String)],
    ) -> Result<ImdDraftCheckReply, String> {
        let kind = match output_kind.trim() {
            k @ ("report" | "website" | "research_goal") => k.to_string(),
            _ => return Err("Choose a supported output kind: report, website, or research_goal.".into()),
        };
        let clean_brief = brief.trim();
        if clean_brief.is_empty() || clean_brief.chars().count() > 8_000 {
            return Err("Brief must be between 1 and 8,000 characters.".into());
        }
        let clean_url = validate_imd_source_url(public_source_url)?;
        let combined = match &clean_url {
            Some(u) => format!("{clean_brief}\n{u}"),
            None => clean_brief.to_string(),
        };
        let mut disclosure_scan = scan_for_disclosure(combined.as_bytes(), private_terms, private_corpus);
        if !disclosure_scan.corpus_overlap_hits.is_empty() { disclosure_scan.passed = false; }
        let token_input = format!("v1|{kind}|{clean_brief}|{}", clean_url.as_deref().unwrap_or(""));
        let scope_note = if private_corpus.is_empty() {
            "Checked locally against secrets, PII, and private terms (no local notes/library corpus matched).".into()
        } else {
            let n = private_corpus.len();
            format!(
                "Checked locally against secrets, PII, private terms, and {n} local private {}.",
                plural(n, "document", "documents")
            )
        };
        Ok(ImdDraftCheckReply {
            output_kind: kind,
            draft_check_token: sha256_hex_bytes(token_input.as_bytes()),
            disclosure_scan,
            browser_handoff_url: format!("{IMD_EXPLORER_BASE_URL}/requests/new"),
            public_source_url: clean_url,
            boundary_notice: format!("{scope_note} Nothing has been sent to api.imd.fun or signed."),
        })
    }
}
