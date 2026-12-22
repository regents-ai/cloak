//! Pure IMD domain models, atomic/watch parsers, snapshot & paid-flow orchestration,
//! and BreakUi preview fixture builder for `cloak-pack-work-markets`.

use chrono::{DateTime, Utc};
use cloak_core::credentials::WalletSigningKey;
use cloak_core::imd::client::{ImdClientError, ImdNetworkPolicy};
use cloak_core::imd::eip712::{
    IMD_CANONICAL_PAY_TO, IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN, IMD_MAINNET_TOKEN_DECIMALS,
    PayerAccountKind, ReviewedPaymentInput, format_atomic_units, parse_u256_be, u256_to_decimal,
};
use cloak_core::imd::journal::{
    ImdJournalError, ImdJournalState, ImdOperationJournal as Journal, ImdTokenCapRule,
    ImdTokenSpendPolicy, OrderAdmissionTrack as Adm, OrderPaymentTrack as Pay,
};
use cloak_core::imd::models::{
    ImdCapabilityMatrix, ImdFactRow, ImdListRow, ImdPageSection, ImdPageView, ImdProgress,
    ImdRoute, ImdTone, ImdWatchEntry, MIN_VALID_UNIX_SECS, parse_imd_lookup,
};
use cloak_core::imd::paid_flow::{
    self as pf, ImdOrderStatusSummary as Order, ImdPaidController as Paid, ImdPaidFlowError,
    ImdPreparedQuote, ImdProposalState, ImdProposalStore as Proposals, ImdRemotePreflightResult,
    ImdRequestProposal, ReqwestImdPaidTransport,
};
use cloak_core::imd::wallet::{
    self as iw, ImdLocalWalletStatus, ImdOnChainWalletStatus, ImdPermit2TxReceipt,
    ImdWalletCustody as Custody, ImdWalletError, ReqwestImdEvmRpcTransport,
};
use cloak_core::imd::{
    CachedImdSnapshot, ImdActionGraph, ImdActionGraphNode, ImdDraftCheckReply, ImdPolicyInput,
};
use cloak_core::privacy_shield::PrivacyShieldPolicy;
use cloak_core::storage::{
    SecretBacking, SecretBackingStatus, SecretStore, read_bounded_regular_file_if_present,
    reject_symlink_path,
};
use cloak_core::taskmarket::collect_private_corpus_from_data_dir;
use cloak_pack_sdk::path_safety::plural;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const DEC: u8 = IMD_MAINNET_TOKEN_DECIMALS;

pub const PRIVATE_JSON_LIMIT: u64 = 1_048_576;
pub const MARKDOWN_LIMIT: u64 = 131_072;
pub const LIBRARY_FILES: &[&str] = &[
    "local-rag.sqlite3",
    "local-rag.sqlite3-wal",
    "local-rag.sqlite3-shm",
    "local-rag.sqlite3-journal",
];
pub const MEMORY_FILES: &[&str] = &[
    "memory/USER.md",
    "memory/MEMORY.md",
    "local-memory/USER.md",
    "local-memory/MEMORY.md",
];

pub const OUTPUTS: &[(&str, &str)] = &[
    ("report", "Report"),
    ("website", "Website"),
    ("research_goal", "Research Goal"),
];

pub const STEPS: &[(u32, &str)] = &[
    (1, "1"),
    (2, "2"),
    (3, "3"),
    (4, "4"),
    (5, "5"),
    (6, "6"),
    (7, "7"),
    (8, "8"),
];

pub const IDENTS: [(&str, &str, &str); 4] = [
    (
        "Watched targets",
        "Public 0x addresses and #seat IDs. Watching grants no control.",
        "Read-only",
    ),
    (
        "Seat ownership",
        "Only the owner can manage a seat on explorer.imd.fun.",
        "External",
    ),
    (
        "Requester wallet",
        "Pays for IMD work separately from your other wallets.",
        "Dedicated",
    ),
    (
        "Managed local workers",
        "Unavailable pending a license.",
        "Unavailable",
    ),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImdServiceSnapshot {
    pub watchlist: Vec<ImdWatchEntry>,
    pub watchlist_load_error: Option<String>,
    pub cached_pages: BTreeMap<String, CachedImdSnapshot>,
    pub quarantined_items: Vec<(String, u64)>,
    pub wallet_status: Option<ImdLocalWalletStatus>,
    pub wallet_load_error: Option<String>,
    pub policy: Option<ImdTokenSpendPolicy>,
    pub orders: Vec<Order>,
    pub has_uncertain_orders: bool,
    pub journal_load_error: Option<String>,
    pub proposals: Vec<ImdRequestProposal>,
    pub proposals_load_error: Option<String>,
    pub capabilities: ImdCapabilityMatrix,
    pub action_graph: ImdActionGraph,
    pub tor_endpoint_ready: bool,
    pub service_generation: u64,
    pub policy_epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImdSpendPolicyInput {
    pub recipient: String,
    pub per_request_cap_atomic: String,
    pub cumulative_cap_atomic: String,
    pub mainnet_opt_in_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImdPermit2Input {
    pub expected_payer: String,
    pub amount_atomic: String,
    pub mainnet_opt_in: bool,
    pub via_tor: bool,
    pub rpc_url_override: Option<String>,
    pub expected_service_generation: u64,
    pub expected_policy_epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImdPreflightInput {
    pub output_kind: String,
    pub brief: String,
    pub public_source_url: Option<String>,
    pub draft_check_token: String,
    pub requested_goal_steps: Option<u32>,
    pub via_tor: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImdQuoteInput {
    pub output_kind: String,
    pub brief: String,
    pub public_source_url: Option<String>,
    pub normalized_input_hash: String,
    pub requested_goal_steps: Option<u32>,
    pub mainnet_opt_in: bool,
    pub via_tor: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImdSubmitQuoteInput {
    pub prepared: ImdPreparedQuote,
    pub expected_reviewed_payload_hash: String,
    pub mainnet_opt_in: bool,
    pub proposal_id: Option<String>,
    pub via_tor: bool,
    pub rpc_url_override: Option<String>,
    pub expected_service_generation: u64,
    pub expected_policy_epoch: u64,
}

#[derive(Debug)]
pub enum ImdWorkError {
    Client(ImdClientError),
    Journal(ImdJournalError),
    Wallet(ImdWalletError),
    Paid(ImdPaidFlowError),
    Blocked(String),
    Runtime(String),
}

impl From<ImdClientError> for ImdWorkError {
    fn from(e: ImdClientError) -> Self {
        Self::Client(e)
    }
}
impl From<ImdJournalError> for ImdWorkError {
    fn from(e: ImdJournalError) -> Self {
        Self::Journal(e)
    }
}
impl From<ImdWalletError> for ImdWorkError {
    fn from(e: ImdWalletError) -> Self {
        Self::Wallet(e)
    }
}
impl From<ImdPaidFlowError> for ImdWorkError {
    fn from(e: ImdPaidFlowError) -> Self {
        Self::Paid(e)
    }
}

pub fn imd_decimal_to_atomic_string(raw: &str, decimals: u8) -> Option<String> {
    let clean = raw.replace(|c: char| c == ',' || c.is_whitespace(), "");
    let (w, f) = clean.split_once('.').unwrap_or((&clean, ""));
    let scale = usize::from(decimals);
    let ok = !(w.is_empty() && f.is_empty())
        && f.len() <= scale
        && w.bytes().chain(f.bytes()).all(|b| b.is_ascii_digit());
    ok.then(|| parse_u256_be(&format!("{w}{f:0<scale$}")).ok())
        .flatten()
        .map(|v| u256_to_decimal(&v))
}

pub fn imd_compare_atomic(lhs: &str, rhs: &str) -> Ordering {
    let (l, r) = (
        lhs.trim().trim_start_matches('0'),
        rhs.trim().trim_start_matches('0'),
    );
    l.len().cmp(&r.len()).then_with(|| l.cmp(r))
}

pub fn imd_format_atomic_display(
    atomic: &str,
    decimals: u8,
    symbol: &str,
    grouped: bool,
) -> String {
    let digits = atomic.trim();
    let mut out = String::new();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        out.push_str(atomic);
    } else {
        let scale = usize::from(decimals);
        let width = scale + 1;
        let padded = format!("{:0>width$}", digits.trim_start_matches('0'));
        let (whole, frac_raw) = padded.split_at(padded.len() - scale);
        for (i, d) in whole.char_indices() {
            if grouped && i > 0 && (whole.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(d);
        }
        let frac = frac_raw[..frac_raw.len().min(6)].trim_end_matches('0');
        if !frac.is_empty() {
            out.push('.');
            out.push_str(frac);
        }
    }
    if !symbol.is_empty() {
        out.push(' ');
        out.push_str(symbol);
    }
    out
}

pub fn imd_parse_watch_batch(raw: &str) -> Option<Vec<ImdRoute>> {
    let mut routes = Vec::new();
    for (i, tok) in raw
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .enumerate()
    {
        let r @ (ImdRoute::Wallet(_) | ImdRoute::Worker(_)) =
            (i < 50).then(|| parse_imd_lookup(tok)).flatten()?
        else {
            return None;
        };
        if !routes.contains(&r) {
            routes.push(r);
        }
    }
    (!routes.is_empty()).then_some(routes)
}

pub fn format_imd_amount(atomic: &str, sym: &str) -> String {
    let c = imd_format_atomic_display(atomic, DEC, "", false);
    if imd_decimal_to_atomic_string(&c, DEC).as_deref() == Some(atomic) {
        imd_format_atomic_display(atomic, DEC, sym, !sym.is_empty())
    } else {
        format_atomic_units(atomic, DEC, sym)
            .map(|s| s.trim_end().to_owned())
            .unwrap_or_else(|_| format!("{atomic} atomic units"))
    }
}

pub fn payer(s: &ImdServiceSnapshot) -> Option<&str> {
    s.wallet_status
        .as_ref()
        .filter(|w| w.configured)?
        .address
        .as_deref()
}

pub fn pol_ready(s: &ImdServiceSnapshot) -> bool {
    s.policy
        .as_ref()
        .is_some_and(|p| !p.allowed_recipients.is_empty() && cap_rule(p).is_some())
}

pub fn watched<'a>(s: &'a ImdServiceSnapshot, r: &ImdRoute) -> Option<&'a ImdWatchEntry> {
    s.watchlist.iter().find(|e| match r {
        ImdRoute::Wallet(a) => e.kind == "wallet" && e.value.eq_ignore_ascii_case(a),
        ImdRoute::Worker(n) => e.kind == "seat" && e.value.parse::<u64>().ok() == Some(*n),
        _ => false,
    })
}

pub fn seat_sum(ids: &[u64]) -> String {
    let c = plural(ids.len(), "Seat NFT", "Seat NFTs");
    let ns = ids
        .iter()
        .take(6)
        .map(|id| format!("#{id}"))
        .collect::<Vec<_>>()
        .join(", ");
    if ns.is_empty() {
        c
    } else {
        format!("{c} · {ns}")
    }
}

pub fn portfolio(ws: &[ImdWatchEntry]) -> String {
    let w = ws.iter().filter(|e| e.kind == "wallet").count();
    let s = ws.iter().filter(|e| e.kind == "seat").count();
    match (w, s) {
        (0, 0) => "No watched wallets or seats yet.".into(),
        (n, 0) => plural(n, "wallet", "wallets"),
        (0, n) => plural(n, "seat", "seats"),
        _ => format!(
            "{} · {}",
            plural(w, "wallet", "wallets"),
            plural(s, "seat", "seats")
        ),
    }
}

pub fn pay_text(t: &Pay) -> (String, Option<&str>) {
    match t {
        Pay::NotRequired => ("Not required".into(), None),
        Pay::Quoted => ("Quoted".into(), None),
        Pay::SignedPending => ("Signed, pending confirmation".into(), None),
        Pay::Confirmed { tx_hash, .. } => ("Confirmed".into(), tx_hash.as_deref()),
        Pay::Refunded { tx_hash } => ("Refunded".into(), tx_hash.as_deref()),
        Pay::Uncertain { reason } => (format!("Uncertain · {reason}"), None),
        Pay::Failed { reason } => (format!("Failed · {reason}"), None),
    }
}

pub fn adm_text(t: &Adm) -> String {
    match t {
        Adm::NotSubmitted => "Not submitted".into(),
        Adm::Pending => "Pending".into(),
        Adm::Expired => "Expired".into(),
        Adm::Accepted { job_id, goal_id } => {
            let mut s = "Accepted".to_owned();
            if let Some(id) = job_id {
                s.push_str(&format!(" · Job {id}"));
            }
            if let Some(id) = goal_id {
                s.push_str(&format!(" · Goal {id}"));
            }
            s
        }
        Adm::RefusedAfterPayment {
            reason,
            refund_status,
        } => format!("Refused after payment · Refund {refund_status} · {reason}"),
    }
}

pub fn order_status(o: &Order) -> String {
    let id = o.order_id.as_deref().unwrap_or(&o.operation_id);
    format!(
        "Order {id} · Payment {} · Admission {}",
        pay_text(&o.payment_track).0,
        adm_text(&o.admission_track)
    )
}

pub fn order_settled(o: &Order) -> bool {
    let acc = matches!(&o.admission_track, Adm::Accepted { job_id, goal_id } if job_id.is_some() || goal_id.is_some());
    matches!(o.payment_track, Pay::Refunded { .. })
        || (matches!(o.payment_track, Pay::Confirmed { .. }) && acc)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum ImdOrderFilter {
    #[default]
    All,
    ActionNeeded,
    Active,
    Settled,
}

impl ImdOrderFilter {
    pub const TABS: [(Self, &'static str); 4] = [
        (Self::All, "All"),
        (Self::ActionNeeded, "Action needed"),
        (Self::Active, "Active"),
        (Self::Settled, "Settled"),
    ];

    pub fn includes(self, o: &Order) -> bool {
        match self {
            Self::All => true,
            Self::ActionNeeded => {
                !order_settled(o)
                    && (matches!(
                        o.payment_track,
                        Pay::SignedPending
                            | Pay::Uncertain { .. }
                            | Pay::Confirmed { .. }
                            | Pay::Failed { .. }
                    ) || matches!(o.admission_track, Adm::RefusedAfterPayment { .. }))
            }
            Self::Active => {
                !order_settled(o)
                    && (matches!(o.payment_track, Pay::Quoted | Pay::SignedPending)
                        || matches!(o.admission_track, Adm::Pending))
            }
            Self::Settled => order_settled(o),
        }
    }
}

fn paths_safe(dir: &Path, names: &[&str]) -> bool {
    names
        .iter()
        .all(|n| reject_symlink_path(&dir.join(n)).is_ok())
}

fn read_json<T: DeserializeOwned + Default>(
    path: &Path,
    limit: u64,
    label: &str,
) -> Result<T, String> {
    let err = |e: &dyn std::fmt::Display| format!("Could not read {label}. {e}");
    match read_bounded_regular_file_if_present(path, limit, label).map_err(|e| err(&e))? {
        None => Ok(T::default()),
        Some(b) => serde_json::from_slice(&b).map_err(|e| err(&e)),
    }
}

fn append_terms(terms: &mut Vec<String>, v: &Value) {
    let mut add = |s: &str| terms.extend(PrivacyShieldPolicy::parse_private_terms(s));
    match v {
        Value::String(s) => add(s),
        Value::Array(a) => a.iter().filter_map(Value::as_str).for_each(add),
        _ => {}
    }
}

fn collect_project_context(
    dir: &Path,
    terms: &mut Vec<String>,
    docs: &mut BTreeMap<String, String>,
) {
    for file in ["config.json", "projects.json"] {
        let Ok(root) = read_json::<Value>(&dir.join(file), PRIVATE_JSON_LIMIT, file) else {
            continue;
        };
        for k in ["privateWords", "private_words"] {
            append_terms(terms, &root[k]);
        }
        let Some(projs) = root.as_array().or_else(|| root["projects"].as_array()) else {
            continue;
        };
        for p in projs {
            for k in ["privateTerms", "private_terms"] {
                append_terms(terms, &p[k]);
            }
            let name = p["name"].as_str().unwrap_or("Untitled");
            for k in ["localNotes", "local_notes"] {
                if let Some(note) = p[k].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    docs.entry(format!("Project note: {name}"))
                        .and_modify(|t| t.push('\n'))
                        .or_default()
                        .push_str(note);
                }
            }
        }
    }
}

fn add_markdown(dir: &Path, rel: &str, label: String, docs: &mut BTreeMap<String, String>) {
    if let Ok(Some(b)) = read_bounded_regular_file_if_present(&dir.join(rel), MARKDOWN_LIMIT, rel)
        && let Ok(body) = String::from_utf8(b)
        && !body.trim().is_empty()
    {
        docs.insert(label, body);
    }
}

pub fn collect_private_context_with_library(
    data_dir: &Path,
    readonly_host_dir: Option<&Path>,
    probe: &str,
    read_library_hits: impl Fn(&Path, &str) -> Vec<(String, String)>,
) -> (Vec<String>, Vec<(String, String)>) {
    let (mut terms, mut docs) = (Vec::new(), BTreeMap::new());
    let host = readonly_host_dir.filter(|d| *d != data_dir);
    for dir in std::iter::once(data_dir).chain(host) {
        collect_project_context(dir, &mut terms, &mut docs);
        for f in ["USER.md", "MEMORY.md"] {
            if dir == data_dir {
                add_markdown(dir, f, format!("Local {f}"), &mut docs);
            } else {
                add_markdown(dir, f, format!("Host {f}"), &mut docs);
                let rel = format!("memory/{f}");
                add_markdown(dir, &rel, format!("Host {rel}"), &mut docs);
            }
        }
    }
    let mut seen = BTreeSet::new();
    terms.retain(|t| seen.insert(t.to_lowercase()));

    let local_lib = data_dir.join("local-rag.sqlite3");
    let lib_safe = paths_safe(data_dir, LIBRARY_FILES);
    let mut corpus = if paths_safe(data_dir, MEMORY_FILES) && lib_safe {
        let extra: Vec<_> = docs.into_iter().collect();
        collect_private_corpus_from_data_dir(data_dir, probe, &extra)
    } else {
        for &f in MEMORY_FILES {
            add_markdown(data_dir, f, f.into(), &mut docs);
        }
        if lib_safe && local_lib.is_file() {
            docs.extend(read_library_hits(&local_lib, probe));
        }
        docs.into_iter().collect()
    };
    if let Some(host) = host
        && !local_lib.is_file()
        && paths_safe(host, LIBRARY_FILES)
        && host.join("local-rag.sqlite3").is_file()
    {
        let mut labels: BTreeSet<_> = corpus.iter().map(|(l, _)| l.clone()).collect();
        let mut extra = if paths_safe(host, MEMORY_FILES) {
            collect_private_corpus_from_data_dir(host, "", &[])
        } else {
            Vec::new()
        };
        extra.extend(read_library_hits(&host.join("local-rag.sqlite3"), probe));
        corpus.extend(extra.into_iter().filter(|(l, _)| labels.insert(l.clone())));
    }
    (terms, corpus)
}

#[derive(Default, Deserialize)]
struct CacheFile {
    pages: BTreeMap<String, CachedImdSnapshot>,
}

#[derive(Default, Deserialize)]
struct ProposalFile {
    proposals: Vec<ImdRequestProposal>,
}

pub fn quarantine_items(root: &Path) -> Vec<(String, u64)> {
    fn scan(root: &Path, dir: &Path, items: &mut BTreeMap<String, u64>) {
        if reject_symlink_path(dir).is_err() {
            return;
        }
        let Ok(rd) = fs::read_dir(dir) else { return };
        for p in rd.flatten().map(|e| e.path()) {
            let Ok(m) = p.symlink_metadata() else {
                continue;
            };
            if dir == root && m.is_dir() {
                scan(root, &p, items);
            } else if m.is_file()
                && let Ok(rel) = p.strip_prefix(root)
            {
                items.insert(rel.to_string_lossy().into_owned(), m.len());
                if items.len() > 64 {
                    items.pop_last();
                }
            }
        }
    }
    let mut items = BTreeMap::new();
    scan(root, root, &mut items);
    items.into_iter().collect()
}

fn gnode(
    action: &str,
    status: &str,
    reason: &str,
    next: &str,
    tool: Option<&str>,
) -> ImdActionGraphNode {
    ImdActionGraphNode {
        action: action.into(),
        status: status.into(),
        reason: reason.into(),
        next_step: next.into(),
        mcp_tool: tool.map(str::to_owned),
    }
}

pub fn snapshot_graph(
    caps: &ImdCapabilityMatrix,
    watches: &[ImdWatchEntry],
    watch_err: bool,
    wallet: Option<&ImdLocalWalletStatus>,
    policy: Option<&ImdTokenSpendPolicy>,
    proposals: &[ImdRequestProposal],
    uncertain: usize,
) -> ImdActionGraph {
    let net_ok = caps.public_reads_allowed;
    let net_st = if net_ok { "ready" } else { "cachedOnly" };
    let net_rsn = caps
        .blocked_reason
        .as_deref()
        .unwrap_or("Public IMD reads are enabled.");
    let has_wallet = wallet.is_some_and(|w| w.configured);
    let has_policy =
        policy.is_some_and(|p| !p.rules.is_empty() && !p.allowed_recipients.is_empty());
    let wallets = watches.iter().filter(|w| w.kind == "wallet").count();
    let seats = watches.iter().filter(|w| w.kind == "seat").count();
    let watch_node = if watch_err {
        gnode(
            "watch_portfolio",
            "blocked",
            "The IMD watchlist or cache could not be read.",
            "Check the saved files before editing your watchlist.",
            None,
        )
    } else if wallets + seats == 0 {
        gnode(
            "watch_portfolio",
            "needsSetup",
            "You have no watched wallets or seats.",
            "Add a public wallet address or seat ID.",
            Some("cloak_imd_get_worker"),
        )
    } else {
        let nxt = if net_ok {
            "Inspect a watched wallet or seat."
        } else {
            net_rsn
        };
        gnode(
            "watch_portfolio",
            net_st,
            "Your watchlist is available.",
            nxt,
            Some("cloak_imd_get_worker"),
        )
    };
    let paid_node = if wallet.is_none() || policy.is_none() {
        gnode(
            "human_paid_checkout",
            "blocked",
            "The IMD wallet or payment history could not be read.",
            "Check wallet access and your backup.",
            None,
        )
    } else if !has_wallet {
        gnode(
            "human_paid_checkout",
            "needsSetup",
            "You need a requester wallet.",
            "Create an IMD wallet and fund it with IMD and ETH.",
            None,
        )
    } else if uncertain > 0 {
        gnode(
            "human_paid_checkout",
            "blocked",
            "A payment still needs confirmation.",
            "Reconcile the order before paying again.",
            Some("cloak_imd_reconcile_order"),
        )
    } else if !has_policy {
        gnode(
            "human_paid_checkout",
            "needsSetup",
            "Spending limits are missing.",
            "Set a recipient and spending limits.",
            None,
        )
    } else if !net_ok {
        gnode(
            "human_paid_checkout",
            "blocked",
            net_rsn,
            "Check your connection settings.",
            None,
        )
    } else {
        gnode(
            "human_paid_checkout",
            "ready",
            "Your wallet and spending limits are set.",
            "Review the quote and approve the payment.",
            Some("cloak_imd_propose_request"),
        )
    };
    let swarm_next = if net_ok {
        "Browse workers and recent activity."
    } else {
        "View saved snapshots."
    };
    ImdActionGraph {
        network_ready: net_ok,
        local_wallet_configured: has_wallet,
        wallet_corrupted: wallet.is_none(),
        spend_policy_configured: has_policy,
        journal_corrupted: policy.is_none(),
        watched_wallets_count: wallets,
        watched_seats_count: seats,
        pending_proposal_count: proposals.iter().filter(|p| !p.state.is_terminal()).count(),
        uncertain_order_count: uncertain,
        canonical_pay_to: IMD_CANONICAL_PAY_TO.into(),
        ownership_boundary:
            "You can hire workers without a seat. Keep seat NFTs in your external wallet.".into(),
        actions: vec![
            watch_node,
            gnode(
                "inspect_public_swarm",
                net_st,
                net_rsn,
                swarm_next,
                Some("cloak_imd_list_workers"),
            ),
            gnode(
                "draft_and_propose_request",
                "ready",
                "You can check drafts locally without a wallet.",
                "Check your brief before proposing a request.",
                Some("cloak_imd_propose_request"),
            ),
            paid_node,
            gnode(
                "owner_seat_controls",
                "externalOnly",
                "Seat controls stay with your external wallet.",
                "Manage seats on explorer.imd.fun.",
                None,
            ),
        ],
    }
}

pub fn unix_now_u64() -> u64 {
    u64::try_from(Utc::now().timestamp()).unwrap_or(0)
}

fn split_res<T, E: ToString>(r: Result<T, E>) -> (Option<T>, Option<String>) {
    match r {
        Ok(v) => (Some(v), None),
        Err(e) => (None, Some(e.to_string())),
    }
}

pub struct ImdWorkCtx {
    pub dir: PathBuf,
    pub host: Option<PathBuf>,
    pub pi: ImdPolicyInput,
    pub svc_gen: u64,
    pub epoch: u64,
}

impl ImdWorkCtx {
    pub fn build_local_snapshot(
        &self,
        wallet_res: Result<ImdLocalWalletStatus, ImdWalletError>,
    ) -> ImdServiceSnapshot {
        let imd = self.dir.join("imd");
        let (wl, wl_err) = split_res(read_json::<Vec<ImdWatchEntry>>(
            &imd.join("watchlist.json"),
            PRIVATE_JSON_LIMIT,
            "IMD watchlist",
        ));
        let (cache, cache_err) = split_res(read_json::<CacheFile>(
            &imd.join("cache.json"),
            64 * 1024 * 1024,
            "IMD cache",
        ));
        let watchlist_load_error = wl_err.or(cache_err);
        let (watchlist, cached_pages) = (wl.unwrap_or_default(), cache.unwrap_or_default().pages);
        let (wallet_status, wallet_load_error) = split_res(wallet_res);
        let (journal, journal_load_error) = split_res(read_json::<ImdJournalState>(
            &Journal::journal_path(&self.dir),
            16 * 1024 * 1024,
            "IMD payment journal",
        ));
        let (policy, orders) = journal.map_or((None, Vec::new()), |st| {
            (
                Some(st.policy),
                st.entries
                    .iter()
                    .map(Paid::sanitized_order_summary)
                    .collect(),
            )
        });
        let uncertain = orders
            .iter()
            .filter(|o| matches!(o.payment_track, Pay::SignedPending | Pay::Uncertain { .. }))
            .count();
        let (props, proposals_load_error) = split_res(read_json::<ProposalFile>(
            &Proposals::proposals_path(&self.dir),
            4 * 1024 * 1024,
            "IMD proposals",
        ));
        let proposals = props.unwrap_or_default().proposals;
        let net = self.pi.to_network_policy();
        let capabilities = net.capabilities(None, &[]);
        let action_graph = snapshot_graph(
            &capabilities,
            &watchlist,
            watchlist_load_error.is_some(),
            wallet_status.as_ref(),
            policy.as_ref(),
            &proposals,
            uncertain,
        );
        ImdServiceSnapshot {
            watchlist,
            watchlist_load_error,
            cached_pages,
            quarantined_items: quarantine_items(&imd.join("quarantine")),
            wallet_status,
            wallet_load_error,
            policy,
            orders,
            has_uncertain_orders: uncertain > 0,
            journal_load_error,
            proposals,
            proposals_load_error,
            capabilities,
            action_graph,
            tor_endpoint_ready: net.tor_ready,
            service_generation: self.svc_gen,
            policy_epoch: self.epoch,
        }
    }

    pub fn allowed(&self) -> Result<ImdNetworkPolicy, ImdWorkError> {
        let net = self.pi.to_network_policy();
        net.check_allowed()?;
        Ok(net)
    }

    pub fn paid_tx(&self) -> Result<(ImdNetworkPolicy, ReqwestImdPaidTransport), ImdWorkError> {
        Ok((
            self.allowed()?,
            ReqwestImdPaidTransport::new(self.pi.via_tor, self.pi.tor_socks_proxy.clone())?,
        ))
    }

    pub fn rpc(&self, url: Option<&str>) -> Result<ReqwestImdEvmRpcTransport, ImdWorkError> {
        Ok(ReqwestImdEvmRpcTransport::new(
            IMD_MAINNET_CHAIN_ID,
            url,
            self.pi.via_tor,
            self.pi.tor_socks_proxy.clone(),
        )?)
    }

    pub fn store(&self) -> SecretStore {
        SecretStore::new(&self.dir)
    }

    pub fn payer(&self, store: &SecretStore) -> Result<String, ImdWorkError> {
        Custody::wallet_status(&self.dir, store)?
            .address
            .ok_or_else(|| ImdWalletError::WalletNotConfigured.into())
    }

    pub fn signing_key(
        &self,
        store: &SecretStore,
        payer: &str,
    ) -> Result<WalletSigningKey, ImdWorkError> {
        let (addr, key) = Custody::load_signing_key(&self.dir, store)?
            .ok_or(ImdWalletError::WalletNotConfigured)?;
        if !addr.eq_ignore_ascii_case(payer.trim()) {
            return Err(ImdWorkError::Blocked(
                "The IMD wallet does not match the reviewed payer.".into(),
            ));
        }
        Ok(key)
    }

    pub fn save_spend_policy(
        &self,
        input: ImdSpendPolicyInput,
    ) -> Result<ImdTokenSpendPolicy, ImdWorkError> {
        let rcpt = input.recipient.trim();
        if rcpt.is_empty() {
            return Err(ImdWorkError::Blocked(
                "Enter the IMD recipient address.".into(),
            ));
        }
        let mut pol = ImdTokenSpendPolicy::with_mainnet_imd_caps(
            rcpt,
            &input.per_request_cap_atomic,
            &input.cumulative_cap_atomic,
        )?;
        pol.mainnet_opt_in_required = input.mainnet_opt_in_required;
        Ok(Journal::set_policy(&self.dir, pol)?.policy)
    }

    pub async fn fetch_onchain_status(
        &self,
        rpc_url: Option<&str>,
        live: impl Fn() -> ImdNetworkPolicy + Send + Sync,
    ) -> Result<ImdOnChainWalletStatus, ImdWorkError> {
        let (net, payer, rpc) = (
            self.allowed()?,
            self.payer(&self.store())?,
            self.rpc(rpc_url)?,
        );
        Ok(iw::fetch_mainnet_imd_status(&rpc, &payer, &net, live).await?)
    }

    pub async fn approve_permit2(
        &self,
        input: ImdPermit2Input,
        live: impl Fn() -> ImdNetworkPolicy + Send + Sync,
    ) -> Result<ImdPermit2TxReceipt, ImdWorkError> {
        let (net, rpc) = (
            self.allowed()?,
            self.rpc(input.rpc_url_override.as_deref())?,
        );
        let _ = Journal::expire_stale_quoted_entries(&self.dir, unix_now_u64());
        let key = self.signing_key(&self.store(), &input.expected_payer)?;
        let params = iw::ImdPermit2ApproveParams {
            chain_id: IMD_MAINNET_CHAIN_ID,
            token_address: IMD_MAINNET_TOKEN.into(),
            expected_payer: input.expected_payer,
            amount_atomic: input.amount_atomic,
            mainnet_opt_in: input.mainnet_opt_in,
        };
        Ok(
            iw::send_bounded_imd_permit2_approve(&self.dir, &rpc, &key, &params, &net, live)
                .await?,
        )
    }

    pub async fn run_remote_preflight(
        &self,
        i: &ImdPreflightInput,
        terms: &[String],
        corpus: &[(String, String)],
        live: impl Fn() -> ImdNetworkPolicy + Send + Sync,
    ) -> Result<ImdRemotePreflightResult, ImdWorkError> {
        let (net, tx) = self.paid_tx()?;
        let params = pf::PreflightCheckParams {
            output_kind: &i.output_kind,
            brief: &i.brief,
            public_source_url: i.public_source_url.as_deref(),
            draft_check_token: &i.draft_check_token,
            requested_goal_steps: i.requested_goal_steps,
            allow_purchased_child_jobs: false,
            private_terms: terms,
            private_corpus: corpus,
        };
        Ok(Paid::check_request_preflight(&tx, &params, &net, live, Utc::now()).await?)
    }

    pub async fn request_paid_quote(
        &self,
        i: &ImdQuoteInput,
        live: impl Fn() -> ImdNetworkPolicy + Send + Sync,
    ) -> Result<ImdPreparedQuote, ImdWorkError> {
        Journal::expire_stale_quoted_entries(&self.dir, unix_now_u64())?;
        let store = self.store();
        let (payer, (net, tx)) = (self.payer(&store)?, self.paid_tx()?);
        let params = pf::QuoteRequestParams {
            output_kind: &i.output_kind,
            brief: &i.brief,
            public_source_url: i.public_source_url.as_deref(),
            normalized_input_hash: &i.normalized_input_hash,
            payer_address: &payer,
            requested_goal_steps: i.requested_goal_steps,
            allow_purchased_child_jobs: false,
            mainnet_opt_in: i.mainnet_opt_in,
        };
        Ok(Paid::request_quote(&self.dir, &store, &tx, &params, &net, live, Utc::now()).await?)
    }

    pub async fn submit_approved_quote(
        &self,
        i: &ImdSubmitQuoteInput,
        live: impl Fn() -> ImdNetworkPolicy + Send + Sync,
    ) -> Result<Order, ImdWorkError> {
        let (now, exp) = (unix_now_u64(), i.prepared.review.expires_at);
        if exp < MIN_VALID_UNIX_SECS as u64 || exp <= now {
            return Err(ImdPaidFlowError::QuoteExpired.into());
        }
        Journal::expire_stale_quoted_entries(&self.dir, now)?;
        let ((net, http), store) = (self.paid_tx()?, self.store());
        let (key, rpc) = (
            self.signing_key(&store, &i.prepared.review.payer)?,
            self.rpc(i.rpc_url_override.as_deref())?,
        );
        let ctx = pf::ApprovedSubmitContext {
            data_dir: &self.dir,
            secret_store: &store,
            http_transport: &http,
            rpc_transport: &rpc,
            wallet_key: &key,
            initial_policy: &net,
        };
        let params = pf::ApprovedSubmitParams {
            prepared: &i.prepared,
            expected_reviewed_payload_hash: &i.expected_reviewed_payload_hash,
            mainnet_opt_in: i.mainnet_opt_in,
            proposal_id: i.proposal_id.as_deref(),
            now: Utc::now(),
        };
        Ok(Paid::sanitized_order_summary(
            &Paid::submit_approved_quote(&ctx, &params, live).await?,
        ))
    }

    pub fn dismiss_proposal(
        &self,
        proposal_id: &str,
        reason: &str,
    ) -> Result<Vec<ImdRequestProposal>, ImdWorkError> {
        Proposals::dismiss(&self.dir, proposal_id, reason)?;
        Ok(Proposals::load_all(&self.dir)?)
    }

    pub async fn reconcile_order(
        &self,
        op_id: &str,
        live: impl Fn() -> ImdNetworkPolicy + Send + Sync,
    ) -> Result<Order, ImdWorkError> {
        let (net, tx) = self.paid_tx()?;
        let entry = Paid::reconcile_operation_remote(
            &self.dir,
            &self.store(),
            &tx,
            op_id,
            &net,
            live,
            Utc::now(),
        )
        .await?;
        Ok(Paid::sanitized_order_summary(&entry))
    }

    pub async fn recover_orders_by_payer(
        &self,
        live: impl Fn() -> ImdNetworkPolicy + Send + Sync,
    ) -> Result<usize, ImdWorkError> {
        let (payer, (net, tx)) = (self.payer(&self.store())?, self.paid_tx()?);
        Ok(
            Paid::recover_orders_by_payer_remote(&self.dir, &tx, &payer, &net, live, Utc::now())
                .await?,
        )
    }
}

pub fn cap_rule(p: &ImdTokenSpendPolicy) -> Option<&ImdTokenCapRule> {
    p.rules.get(&ImdTokenCapRule::key(
        IMD_MAINNET_CHAIN_ID,
        IMD_MAINNET_TOKEN,
    ))
}

pub fn quote_secs(q: &ImdPreparedQuote) -> u64 {
    let e = q.review.expires_at;
    if e < MIN_VALID_UNIX_SECS as u64 {
        0
    } else {
        e.saturating_sub(Utc::now().timestamp().max(0) as u64)
    }
}

pub fn owned_seats(page: &ImdPageView) -> Vec<u64> {
    let mut s: Vec<_> = page
        .sections
        .iter()
        .flat_map(|s| &s.rows)
        .filter_map(|r| match &r.target {
            Some(ImdRoute::Worker(id)) => Some(*id),
            _ => None,
        })
        .collect();
    s.sort_unstable();
    s.dedup();
    s
}

pub fn parse_rate_limit_until(msg: &str) -> Option<DateTime<Utc>> {
    msg.split_once("until ")
        .and_then(|(_, t)| t.split_once(')'))
        .and_then(|(d, _)| DateTime::parse_from_rfc3339(d).ok())
        .map(|d| d.with_timezone(&Utc))
}

pub struct ImdPreviewSeed<'a> {
    pub n_rows: usize,
    pub worst: bool,
    pub worst_name: &'a str,
    pub worst_hash: &'a str,
    pub worst_cjk: &'a str,
    pub worst_markup: &'a str,
    pub worst_emoji: &'a str,
    pub worst_url: &'a str,
}

pub struct ImdPreviewBundle {
    pub watchlist: Vec<ImdWatchEntry>,
    pub cached_pages: BTreeMap<String, CachedImdSnapshot>,
    pub quarantined_items: Vec<(String, u64)>,
    pub wallet_status: Option<ImdLocalWalletStatus>,
    pub wallet_load_error: Option<String>,
    pub policy: Option<ImdTokenSpendPolicy>,
    pub orders: Vec<Order>,
    pub has_uncertain_orders: bool,
    pub proposals: Vec<ImdRequestProposal>,
    pub capabilities: ImdCapabilityMatrix,
    pub action_graph: ImdActionGraph,
    pub onchain: Option<ImdOnChainWalletStatus>,
    pub draft_check: Option<ImdDraftCheckReply>,
    pub preflight: Option<ImdRemotePreflightResult>,
    pub quote: Option<ImdPreparedQuote>,
}

/// Preview data never opens a profile, contacts IMD, or asks the OS for wallet access.
pub fn build_preview_bundle(
    seed: &ImdPreviewSeed<'_>,
    format_amt: impl Fn(&str, &str) -> String,
) -> ImdPreviewBundle {
    const WHEN: &str = "2026-12-21T12:00:00Z";
    const ADDR: &str = "0x1111111111111111111111111111111111111111";
    const MAX: &str =
        "115792089237316195423570985008687907853269984665640564039457584007913129639935";
    let (n_rows, worst, h) = (seed.n_rows, seed.worst, seed.worst_hash);
    let cfg = n_rows > 0;
    let atomic = if worst { MAX } else { "2500000000000000000" };
    let label = if worst {
        seed.worst_name
    } else {
        "Research team"
    };
    let detail = if worst {
        format!(
            "{} · {} · {}",
            seed.worst_cjk, seed.worst_markup, seed.worst_emoji
        )
    } else {
        "Summarize the public research notes.".into()
    };
    let mut cached_pages = BTreeMap::new();
    for route in [ImdRoute::Workers, ImdRoute::Activity] {
        let wkr = route == ImdRoute::Workers;
        let ttl = if wkr { "Workers" } else { "Network activity" };
        let rows = (0..n_rows)
            .map(|n| {
                let s = if worst && n == 0 {
                    u64::MAX
                } else {
                    n as u64 + 1
                };
                let tgt = if wkr {
                    ImdRoute::Worker(s)
                } else {
                    ImdRoute::Job(Uuid::from_u128(s.into()))
                };
                ImdListRow::new(
                    format!("{label} · #{s}"),
                    &detail,
                    "Working",
                    ImdTone::Working,
                    Some(tgt),
                )
            })
            .collect();
        let mut sec = ImdPageSection::with_rows(ttl, rows, Some("No records to display."));
        if worst {
            sec.headline = Some(seed.worst_cjk.into());
            sec.progress = Some(ImdProgress {
                unit: "steps".into(),
                accepted: u64::MAX - 1,
                total: u64::MAX,
            });
            sec.facts.push(ImdFactRow {
                label: seed.worst_emoji.into(),
                value: h.into(),
                tone: None,
                copyable: true,
            });
        }
        if cfg {
            let page = ImdPageView {
                summary: format!("{ttl} · {n_rows}"),
                sections: vec![sec],
                ..Default::default()
            };
            let c = CachedImdSnapshot {
                route: route.clone(),
                page,
                previous_summary: None,
                received_at: WHEN.into(),
                as_of: WHEN.into(),
                version_commit: None,
            };
            cached_pages.insert(route.cache_key(), c);
        }
    }
    let watchlist = (0..n_rows)
        .map(|n| {
            let w = n % 2 == 1;
            let value = if w {
                format!("0x{n:040x}")
            } else if worst && n == 0 {
                u64::MAX.to_string()
            } else {
                (n + 1).to_string()
            };
            ImdWatchEntry {
                kind: if w { "wallet" } else { "seat" }.into(),
                value,
                label: Some(label.into()),
                added_at: WHEN.into(),
            }
        })
        .collect();
    let proposals = (0..n_rows)
        .map(|n| ImdRequestProposal {
            proposal_id: format!("preview-proposal-{n}"),
            output_kind: "report".into(),
            brief: format!("{detail} · {}", n + 1),
            public_source_url: worst.then(|| seed.worst_url.into()),
            goal_bounds: None,
            draft_check_token: String::new(),
            boundary_notice: "Preview only".into(),
            state: ImdProposalState::Prepared,
            created_at: WHEN.into(),
            updated_at: WHEN.into(),
        })
        .collect();
    let mk_conf = || Pay::Confirmed {
        tx_hash: Some(h.into()),
        amount_atomic: atomic.into(),
        payer: ADDR.into(),
    };
    let orders = (0..n_rows)
        .map(|n| {
            let (payment_track, admission_track) = match n % 4 {
                0 if worst => (
                    mk_conf(),
                    Adm::RefusedAfterPayment {
                        reason: seed.worst_markup.into(),
                        refund_status: "unverified".into(),
                    },
                ),
                1 => (
                    Pay::Uncertain {
                        reason: "Confirmation interrupted".into(),
                    },
                    Adm::Pending,
                ),
                2 => (Pay::Quoted, Adm::NotSubmitted),
                3 => (
                    Pay::Refunded {
                        tx_hash: Some(h.into()),
                    },
                    Adm::Expired,
                ),
                _ => (
                    mk_conf(),
                    Adm::Accepted {
                        job_id: Some(Uuid::from_u128(n as u128 + 1)),
                        goal_id: None,
                    },
                ),
            };
            Order {
                operation_id: format!("preview-operation-{n}"),
                order_id: Some(format!("preview-order-{n}")),
                chain_id: 1,
                token_address: IMD_MAINNET_TOKEN.into(),
                amount_atomic: atomic.into(),
                pay_to: IMD_CANONICAL_PAY_TO.into(),
                payment_track,
                admission_track,
                created_at: WHEN.into(),
                updated_at: WHEN.into(),
            }
        })
        .collect();
    let policy = if cfg {
        ImdTokenSpendPolicy::with_mainnet_imd_caps(
            IMD_CANONICAL_PAY_TO,
            "5000000000000000000",
            "25000000000000000000",
        )
        .ok()
    } else {
        Some(ImdTokenSpendPolicy::default())
    };
    let (onchain, draft_check, preflight, quote) = if cfg {
        (
            Some(ImdOnChainWalletStatus {
                chain_id: 1,
                payer_address: ADDR.into(),
                payer_kind: PayerAccountKind::Eoa,
                token_address: IMD_MAINNET_TOKEN.into(),
                token_symbol: "IMD".into(),
                token_decimals: DEC,
                token_balance_atomic: atomic.into(),
                token_balance_display: format_amt(atomic, "IMD"),
                permit2_allowance_atomic: atomic.into(),
                permit2_allowance_display: format_amt(atomic, "IMD"),
                unlimited_allowance_detected: worst,
                eth_balance_wei: "1000000000000000".into(),
                eth_balance_display: "0.001 ETH".into(),
                has_minimum_gas: true,
            }),
            Some(ImdDraftCheckReply {
                output_kind: "report".into(),
                draft_check_token: String::new(),
                disclosure_scan: cloak_core::taskmarket::ArtifactLeakScan {
                    passed: true,
                    ..Default::default()
                },
                browser_handoff_url: "https://explorer.imd.fun/requests/new".into(),
                public_source_url: None,
                boundary_notice: "Synthetic disclosure result. Nothing was sent.".into(),
            }),
            Some(ImdRemotePreflightResult {
                kind: "report".into(),
                normalized_input_hash: h.into(),
                blockers: Vec::new(),
                suggestions: vec![detail],
                plan_summary: Some(label.into()),
                effective_max_steps: None,
                proposes_purchased_child_jobs: false,
            }),
            Some(ImdPreparedQuote {
                operation_id: "preview-operation".into(),
                request_key: String::new(),
                order_id: "preview-order".into(),
                bearer_secret_id: String::new(),
                resource: String::new(),
                requester_scope_hash: String::new(),
                policy_version: String::new(),
                valid_after: 0,
                reviewed_payload_hash: h.into(),
                review: ReviewedPaymentInput {
                    normalized_input_hash: h.into(),
                    payer: ADDR.into(),
                    quote_id: "preview-quote".into(),
                    quote_hash: h.into(),
                    action: "job.open".into(),
                    chain_id: 1,
                    token_address: IMD_MAINNET_TOKEN.into(),
                    amount_atomic: atomic.into(),
                    pay_to: IMD_CANONICAL_PAY_TO.into(),
                    expires_at: if worst { 0 } else { 4_102_444_800 },
                },
            }),
        )
    } else {
        (None, None, None, None)
    };
    ImdPreviewBundle {
        watchlist,
        cached_pages,
        quarantined_items: worst
            .then(|| (seed.worst_name.into(), u64::MAX))
            .into_iter()
            .collect(),
        wallet_status: Some(ImdLocalWalletStatus {
            configured: cfg,
            address: cfg.then(|| ADDR.into()),
            backing: SecretBackingStatus::from_backing(SecretBacking::MacosKeychain),
        }),
        wallet_load_error: worst
            .then(|| "The saved IMD wallet is corrupted and could not be read.".into()),
        policy,
        orders,
        has_uncertain_orders: n_rows > 1,
        proposals,
        capabilities: ImdCapabilityMatrix {
            public_reads_allowed: false,
            unknown_server_actions: worst
                .then(|| seed.worst_markup.into())
                .into_iter()
                .collect(),
            summary: "Preview only. No IMD connection.".into(),
            blocked_reason: None,
        },
        action_graph: ImdActionGraph {
            network_ready: false,
            local_wallet_configured: cfg,
            wallet_corrupted: worst,
            spend_policy_configured: cfg,
            journal_corrupted: false,
            watched_wallets_count: n_rows / 2,
            watched_seats_count: n_rows.div_ceil(2),
            pending_proposal_count: n_rows,
            uncertain_order_count: n_rows / 4,
            canonical_pay_to: IMD_CANONICAL_PAY_TO.into(),
            ownership_boundary: String::new(),
            actions: Vec::new(),
        },
        onchain,
        draft_check,
        preflight,
        quote,
    }
}

pub fn imd_shortfalls(
    contract_bad: bool,
    onchain: Option<&ImdOnChainWalletStatus>,
    q: &ImdPreparedQuote,
) -> Vec<&'static str> {
    if contract_bad {
        return vec!["This wallet is a contract. IMD requires an EOA or EIP-7702 account."];
    }
    let Some(st) = onchain else {
        return vec!["Refresh balances to check the payer, IMD, gas and Permit2 allowance."];
    };
    let a = &q.review.amount_atomic;
    [
        (
            !st.payer_address.eq_ignore_ascii_case(&q.review.payer),
            "Refresh balances for the wallet named in the quote.",
        ),
        (
            imd_compare_atomic(&st.token_balance_atomic, a).is_lt(),
            "The IMD balance is below the quoted amount.",
        ),
        (
            imd_compare_atomic(&st.permit2_allowance_atomic, a).is_lt(),
            "The Permit2 allowance is below the quoted amount.",
        ),
        (!st.has_minimum_gas, "Add ETH for gas before paying."),
        (
            st.unlimited_allowance_detected,
            "Revoke the unlimited allowance and set a bounded amount.",
        ),
    ]
    .into_iter()
    .filter_map(|(b, m)| b.then_some(m))
    .collect()
}
