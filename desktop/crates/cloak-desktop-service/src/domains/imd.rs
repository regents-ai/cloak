//! IMD public watches, disclosure checks and owner-approved paid requests.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use cloak_core::credentials::WalletSigningKey;
use cloak_core::imd::client::{ImdClientError, ImdNetworkPolicy};
use cloak_core::imd::eip712::{
    IMD_CANONICAL_PAY_TO, IMD_MAINNET_CHAIN_ID, IMD_MAINNET_TOKEN, parse_u256_be, u256_to_decimal,
};
use cloak_core::imd::journal::{
    ImdJournalError, ImdJournalState, ImdOperationJournal as Journal, ImdTokenSpendPolicy,
    OrderPaymentTrack,
};
use cloak_core::imd::models::{
    ImdCapabilityMatrix, ImdRoute, ImdWatchEntry, MIN_VALID_UNIX_SECS, parse_imd_lookup,
};
use cloak_core::imd::paid_flow::{
    self as pf, ImdOrderStatusSummary, ImdPaidController as Paid, ImdPaidFlowError,
    ImdPreparedQuote, ImdProposalStore as Proposals, ImdRemotePreflightResult, ImdRequestProposal,
    ReqwestImdPaidTransport,
};
use cloak_core::imd::wallet::{
    self as iw, IMD_WALLET_AAD, ImdLocalWalletStatus, ImdOnChainWalletStatus, ImdPermit2TxReceipt,
    ImdWalletCustody as Custody, ImdWalletError, ReqwestImdEvmRpcTransport,
};
use cloak_core::imd::{
    CachedImdSnapshot, ImdActionGraph, ImdActionGraphNode, ImdController as Ctrl,
    ImdDraftCheckReply, ImdInspectReply, ImdPolicyInput,
};
use cloak_core::privacy_shield::PrivacyShieldPolicy;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{
    SecretBackingStatus, SecretStore, read_bounded_regular_file_if_present, reject_symlink_path,
};
use cloak_core::taskmarket::{
    EvmSecp256k1Signer, PaymentSigner, collect_private_corpus_from_data_dir,
    extract_overlap_probe_query,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::domains::door_gateway::discover_live_tor_proxy;
use crate::domains::wallet_review::custody_bridge::wipe_bytes;
use crate::service::{DesktopService, PresenceEvidence, ServiceError, wire_to_profile};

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
    pub orders: Vec<ImdOrderStatusSummary>,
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

fn rate_limited(s: u64, u: &str) -> ServiceError {
    ServiceError::Runtime(format!(
        "IMD paused requests. Retry after {s}s (until {u})."
    ))
}

impl From<ImdClientError> for ServiceError {
    fn from(e: ImdClientError) -> Self {
        match e {
            ImdClientError::RateLimited {
                retry_after_secs: s,
                retry_after_rfc3339: u,
            } => rate_limited(s, &u),
            ImdClientError::Blocked(_) | ImdClientError::PolicyChanged => {
                Self::ExecutionBlocked(e.to_string())
            }
            _ => Self::Runtime(e.to_string()),
        }
    }
}

impl From<ImdJournalError> for ServiceError {
    fn from(e: ImdJournalError) -> Self {
        match e {
            ImdJournalError::Storage(_) => Self::Runtime(e.to_string()),
            _ => Self::ExecutionBlocked(e.to_string()),
        }
    }
}

impl From<ImdWalletError> for ServiceError {
    fn from(e: ImdWalletError) -> Self {
        match e {
            ImdWalletError::Journal(j) => j.into(),
            ImdWalletError::Rpc(_) | ImdWalletError::Storage(_) => Self::Runtime(e.to_string()),
            _ => Self::ExecutionBlocked(e.to_string()),
        }
    }
}

impl From<ImdPaidFlowError> for ServiceError {
    fn from(e: ImdPaidFlowError) -> Self {
        use ImdPaidFlowError as E;
        match e {
            E::RateLimited {
                retry_after_secs: s,
                retry_after_rfc3339: u,
            } => rate_limited(s, &u),
            E::Wallet(w) => w.into(),
            E::Journal(j) => j.into(),
            E::MissingBearerSecret(_) => Self::ExecutionBlocked(
                "The saved IMD order credential is unavailable on this device.".into(),
            ),
            E::Http { .. } | E::Incompatible(_) | E::Unreachable(_) | E::Storage(_) => {
                Self::Runtime(e.to_string())
            }
            _ => Self::ExecutionBlocked(e.to_string()),
        }
    }
}

const PRIVATE_JSON_LIMIT: u64 = 1_048_576;
const MARKDOWN_LIMIT: u64 = 131_072;
const LIBRARY_FILES: &[&str] = &[
    "local-rag.sqlite3",
    "local-rag.sqlite3-wal",
    "local-rag.sqlite3-shm",
    "local-rag.sqlite3-journal",
];
const MEMORY_FILES: &[&str] = &[
    "memory/USER.md",
    "memory/MEMORY.md",
    "local-memory/USER.md",
    "local-memory/MEMORY.md",
];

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

fn read_library_hits(path: &Path, probe: &str) -> rusqlite::Result<Vec<(String, String)>> {
    use rusqlite::{Connection, OpenFlags};

    let q = extract_overlap_probe_query(probe);
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let terms = q
        .split_whitespace()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(" OR ");
    #[cfg(target_os = "macos")]
    let path = match path.strip_prefix("/") {
        Ok(r) if r.starts_with("tmp") || r.starts_with("var") => Path::new("/private").join(r),
        _ => path.to_owned(),
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let db = if path.with_file_name("local-rag.sqlite3-wal").is_file() {
        Connection::open_with_flags(path, flags)?
    } else {
        let s = path
            .to_str()
            .ok_or_else(|| rusqlite::Error::InvalidPath(path.to_path_buf()))?;
        let esc = s
            .replace('%', "%25")
            .replace('?', "%3f")
            .replace('#', "%23");
        Connection::open_with_flags(
            format!("file:{esc}?immutable=1"),
            flags | OpenFlags::SQLITE_OPEN_URI,
        )?
    };
    let mut stmt = db.prepare(
        "SELECT c.relative_path, substr(c.content, 1, 131072)
         FROM chunks_fts JOIN chunks c ON c.id = chunks_fts.rowid
         WHERE chunks_fts MATCH ?1 ORDER BY bm25(chunks_fts, 2.5, 2.0, 1.5, 1.5, 1.0) LIMIT 12",
    )?;
    stmt.query_map([terms], |r| {
        Ok((format!("Library: {}", r.get::<_, String>(0)?), r.get(1)?))
    })?
    .collect()
}

fn collect_imd_private_context(
    data_dir: &Path,
    readonly_host_dir: Option<&Path>,
    probe: &str,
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
        if lib_safe
            && local_lib.is_file()
            && let Ok(hits) = read_library_hits(&local_lib, probe)
        {
            docs.extend(hits);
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
        if let Ok(hits) = read_library_hits(&host.join("local-rag.sqlite3"), probe) {
            extra.extend(hits);
        }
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

fn quarantine_items(root: &Path) -> Vec<(String, u64)> {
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

fn read_wallet_bytes(store: &SecretStore, sealed: &[u8]) -> Result<Vec<u8>, ImdWalletError> {
    #[cfg(not(windows))]
    {
        use chacha20poly1305::{
            ChaCha20Poly1305, KeyInit, Nonce,
            aead::{Aead, Payload},
        };
        use cloak_core::storage::SecretBacking;

        let kp = store.legacy_local_key_path();
        reject_symlink_path(&kp)?;
        if kp.try_exists()? {
            if SecretStore::envelope_backing(sealed) != Some(SecretBacking::LocalKeyFile) {
                return Err(ImdWalletError::Storage(
                    "Cannot verify the wallet while legacy key migration is pending.".into(),
                ));
            }
            let bad = || ImdWalletError::CorruptedWallet("Invalid sealed wallet.".into());
            let nonce = sealed.get(8..20).ok_or_else(bad)?;
            let mut key =
                read_bounded_regular_file_if_present(&kp, 32, "local key")?.ok_or_else(bad)?;
            let cipher = ChaCha20Poly1305::new_from_slice(&key);
            wipe_bytes(&mut key);
            let payload = Payload {
                msg: &sealed[20..],
                aad: IMD_WALLET_AAD,
            };
            return cipher
                .map_err(|_| bad())?
                .decrypt(Nonce::from_slice(nonce), payload)
                .map_err(|_| bad());
        }
    }
    store
        .unprotect(sealed, IMD_WALLET_AAD)
        .map_err(|e| ImdWalletError::CorruptedWallet(e.to_string()))
}

fn read_wallet_status(dir: &Path) -> Result<ImdLocalWalletStatus, ImdWalletError> {
    let store = SecretStore::new(dir);
    let path = Custody::wallet_seal_path(dir);
    let Some(sealed) = read_bounded_regular_file_if_present(&path, 64 * 1024, "IMD wallet")? else {
        return Ok(ImdLocalWalletStatus {
            configured: false,
            address: None,
            backing: store.backing_status(),
        });
    };
    let bytes = read_wallet_bytes(&store, &sealed)?;
    let bad = || ImdWalletError::CorruptedWallet("Invalid wallet key.".into());
    let key = String::from_utf8(bytes).map_err(|e| {
        wipe_bytes(&mut e.into_bytes());
        bad()
    })?;
    let t = key.trim();
    let hex = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t);
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        wipe_bytes(&mut key.into_bytes());
        return Err(bad());
    }
    let signer = EvmSecp256k1Signer::from_private_key_hex(key).map_err(|_| bad())?;
    let backing = SecretStore::envelope_backing(&sealed).ok_or_else(bad)?;
    Ok(ImdLocalWalletStatus {
        configured: true,
        address: Some(signer.payer_address().to_owned()),
        backing: SecretBackingStatus::from_backing(backing),
    })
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

fn snapshot_graph(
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

fn unix_now_u64() -> u64 {
    u64::try_from(Utc::now().timestamp()).unwrap_or(0)
}

fn split_res<T, E: ToString>(r: Result<T, E>) -> (Option<T>, Option<String>) {
    match r {
        Ok(v) => (Some(v), None),
        Err(e) => (None, Some(e.to_string())),
    }
}

struct ImdCtx {
    dir: PathBuf,
    host: Option<PathBuf>,
    pi: ImdPolicyInput,
    svc_gen: u64,
    epoch: u64,
}

impl ImdCtx {
    fn private_ctx(&self, brief: &str, url: Option<&str>) -> (Vec<String>, Vec<(String, String)>) {
        let probe = format!("{brief}\n{}", url.unwrap_or_default());
        collect_imd_private_context(&self.dir, self.host.as_deref(), &probe)
    }

    fn allowed(&self) -> Result<ImdNetworkPolicy, ServiceError> {
        let net = self.pi.to_network_policy();
        net.check_allowed()?;
        Ok(net)
    }

    fn paid_tx(&self) -> Result<(ImdNetworkPolicy, ReqwestImdPaidTransport), ServiceError> {
        Ok((
            self.allowed()?,
            ReqwestImdPaidTransport::new(self.pi.via_tor, self.pi.tor_socks_proxy.clone())?,
        ))
    }

    fn rpc(&self, url: Option<&str>) -> Result<ReqwestImdEvmRpcTransport, ServiceError> {
        Ok(ReqwestImdEvmRpcTransport::new(
            IMD_MAINNET_CHAIN_ID,
            url,
            self.pi.via_tor,
            self.pi.tor_socks_proxy.clone(),
        )?)
    }

    fn store(&self) -> SecretStore {
        SecretStore::new(&self.dir)
    }

    fn payer(&self, store: &SecretStore) -> Result<String, ServiceError> {
        Custody::wallet_status(&self.dir, store)?
            .address
            .ok_or_else(|| ImdWalletError::WalletNotConfigured.into())
    }

    fn signing_key(
        &self,
        store: &SecretStore,
        payer: &str,
    ) -> Result<WalletSigningKey, ServiceError> {
        let (addr, key) = Custody::load_signing_key(&self.dir, store)?
            .ok_or(ImdWalletError::WalletNotConfigured)?;
        if !addr.eq_ignore_ascii_case(payer.trim()) {
            return Err(ServiceError::ExecutionBlocked(
                "The IMD wallet does not match the reviewed payer.".into(),
            ));
        }
        Ok(key)
    }
}

impl DesktopService {
    fn live_imd_ctx(&self, via_tor: bool, require_unlocked: bool) -> Result<ImdCtx, ServiceError> {
        let g = self.lock_inner();
        if require_unlocked {
            g.require_wallet_unlocked()?;
        }
        let dir = g
            .db_path
            .parent()
            .unwrap_or(&g.workspace_agent.workspace_root)
            .to_path_buf();
        let host = g.readonly_host_dir.clone();
        let locked = g.meta.locked;
        let profile = if locked {
            SecurityProfile::LocalOnly
        } else {
            wire_to_profile(&g.meta.security_profile)
        };
        let offline = locked || g.meta.offline_session_enforced;
        let tor_avail = !locked && g.meta.tor_available;
        let (svc_gen, epoch) = (g.meta.service_generation, g.meta.policy_epoch);
        drop(g);
        let tor_socks_proxy = discover_live_tor_proxy(&dir, host.as_deref(), tor_avail);
        Ok(ImdCtx {
            dir,
            host,
            pi: ImdPolicyInput {
                security_profile: profile,
                offline_session_enforced: offline,
                via_tor,
                tor_socks_proxy,
            },
            svc_gen,
            epoch,
        })
    }

    fn live_imd_policy(
        &self,
        via_tor: bool,
    ) -> impl Fn() -> ImdNetworkPolicy + Send + Sync + 'static {
        let svc = self.clone();
        let (svc_gen, epoch) =
            self.with_inner(|g| (g.meta.service_generation, g.meta.policy_epoch));
        move || match svc.live_imd_ctx(via_tor, true) {
            Ok(c) if (c.svc_gen, c.epoch) == (svc_gen, epoch) => c.pi.to_network_policy(),
            _ => ImdNetworkPolicy {
                profile: SecurityProfile::LocalOnly,
                offline: true,
                via_tor,
                tor_ready: false,
            },
        }
    }

    fn verify_imd_presence(
        &self,
        p: &PresenceEvidence,
        exp_gen: u64,
        exp_ep: u64,
    ) -> Result<(), ServiceError> {
        let mut g = self.lock_inner();
        g.require_wallet_unlocked()?;
        if g.meta.service_generation != exp_gen || g.meta.policy_epoch != exp_ep {
            return Err(ServiceError::StaleRevisionOrGeneration {
                expected_rev: exp_ep,
                got_rev: g.meta.policy_epoch,
                expected_gen: exp_gen,
                got_gen: g.meta.service_generation,
            });
        }
        if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, p, true) {
            return Err(ServiceError::PresenceFailed(
                "Verify your identity again to approve this IMD action.".into(),
            ));
        }
        Ok(())
    }

    /// Reads local state without recovery, lock files, wallet migration or quote expiry.
    pub fn imd_local_snapshot(&self, via_tor: bool) -> Result<ImdServiceSnapshot, ServiceError> {
        let c = self.live_imd_ctx(via_tor, false)?;
        let imd = c.dir.join("imd");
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
        let (wallet_status, wallet_load_error) = split_res(read_wallet_status(&c.dir));
        let (journal, journal_load_error) = split_res(read_json::<ImdJournalState>(
            &Journal::journal_path(&c.dir),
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
            .filter(|o| {
                matches!(
                    o.payment_track,
                    OrderPaymentTrack::SignedPending | OrderPaymentTrack::Uncertain { .. }
                )
            })
            .count();
        let (props, proposals_load_error) = split_res(read_json::<ProposalFile>(
            &Proposals::proposals_path(&c.dir),
            4 * 1024 * 1024,
            "IMD proposals",
        ));
        let proposals = props.unwrap_or_default().proposals;
        let net = c.pi.to_network_policy();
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
        Ok(ImdServiceSnapshot {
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
            service_generation: c.svc_gen,
            policy_epoch: c.epoch,
        })
    }

    pub fn imd_add_watch_target(
        &self,
        raw: &str,
        label: Option<&str>,
    ) -> Result<Vec<ImdWatchEntry>, ServiceError> {
        let c = self.live_imd_ctx(false, true)?;
        Ctrl::add_watch_target(&c.dir, raw, label).map_err(ServiceError::ExecutionBlocked)
    }

    pub fn imd_remove_watch_target(
        &self,
        kind: &str,
        value: &str,
    ) -> Result<Vec<ImdWatchEntry>, ServiceError> {
        let c = self.live_imd_ctx(false, true)?;
        Ctrl::remove_watch_target(&c.dir, kind, value).map_err(ServiceError::Runtime)
    }

    pub fn imd_check_draft_disclosure(
        &self,
        output_kind: &str,
        brief: &str,
        url: Option<&str>,
    ) -> Result<ImdDraftCheckReply, ServiceError> {
        let c = self.live_imd_ctx(false, true)?;
        let (terms, corpus) = c.private_ctx(brief, url);
        Ctrl::check_draft_disclosure(output_kind, brief, url, &terms, &corpus)
            .map_err(ServiceError::ExecutionBlocked)
    }

    pub async fn imd_inspect_route(
        &self,
        route: ImdRoute,
        via_tor: bool,
        req_id: Option<String>,
    ) -> Result<ImdInspectReply, ServiceError> {
        let c = self.live_imd_ctx(via_tor, true)?;
        let live = self.live_imd_policy(via_tor);
        Ok(Ctrl::inspect_or_cached_live(&c.dir, &route, &c.pi, live, req_id.as_deref()).await?)
    }

    pub fn imd_create_wallet(&self) -> Result<ImdLocalWalletStatus, ServiceError> {
        let c = self.live_imd_ctx(false, true)?;
        Ok(Custody::create_dedicated_wallet(&c.dir, &c.store())?)
    }

    pub fn imd_save_spend_policy(
        &self,
        input: ImdSpendPolicyInput,
    ) -> Result<ImdTokenSpendPolicy, ServiceError> {
        let c = self.live_imd_ctx(false, true)?;
        let rcpt = input.recipient.trim();
        if rcpt.is_empty() {
            return Err(ServiceError::ExecutionBlocked(
                "Enter the IMD recipient address.".into(),
            ));
        }
        let mut pol = ImdTokenSpendPolicy::with_mainnet_imd_caps(
            rcpt,
            &input.per_request_cap_atomic,
            &input.cumulative_cap_atomic,
        )?;
        pol.mainnet_opt_in_required = input.mainnet_opt_in_required;
        Ok(Journal::set_policy(&c.dir, pol)?.policy)
    }

    pub async fn imd_fetch_onchain_status(
        &self,
        via_tor: bool,
        rpc_url: Option<String>,
    ) -> Result<ImdOnChainWalletStatus, ServiceError> {
        let c = self.live_imd_ctx(via_tor, true)?;
        let (net, payer, rpc) = (
            c.allowed()?,
            c.payer(&c.store())?,
            c.rpc(rpc_url.as_deref())?,
        );
        Ok(iw::fetch_mainnet_imd_status(&rpc, &payer, &net, self.live_imd_policy(via_tor)).await?)
    }

    pub async fn imd_approve_permit2(
        &self,
        input: ImdPermit2Input,
        presence: &PresenceEvidence,
    ) -> Result<ImdPermit2TxReceipt, ServiceError> {
        let live = self.live_imd_policy(input.via_tor);
        self.verify_imd_presence(
            presence,
            input.expected_service_generation,
            input.expected_policy_epoch,
        )?;
        let c = self.live_imd_ctx(input.via_tor, true)?;
        let (net, rpc) = (c.allowed()?, c.rpc(input.rpc_url_override.as_deref())?);
        let _ = Journal::expire_stale_quoted_entries(&c.dir, unix_now_u64());
        let key = c.signing_key(&c.store(), &input.expected_payer)?;
        let params = iw::ImdPermit2ApproveParams {
            chain_id: IMD_MAINNET_CHAIN_ID,
            token_address: IMD_MAINNET_TOKEN.into(),
            expected_payer: input.expected_payer,
            amount_atomic: input.amount_atomic,
            mainnet_opt_in: input.mainnet_opt_in,
        };
        Ok(iw::send_bounded_imd_permit2_approve(&c.dir, &rpc, &key, &params, &net, live).await?)
    }

    pub async fn imd_run_remote_preflight(
        &self,
        i: ImdPreflightInput,
    ) -> Result<ImdRemotePreflightResult, ServiceError> {
        let c = self.live_imd_ctx(i.via_tor, true)?;
        let ((net, tx), (terms, corpus)) = (
            c.paid_tx()?,
            c.private_ctx(&i.brief, i.public_source_url.as_deref()),
        );
        let params = pf::PreflightCheckParams {
            output_kind: &i.output_kind,
            brief: &i.brief,
            public_source_url: i.public_source_url.as_deref(),
            draft_check_token: &i.draft_check_token,
            requested_goal_steps: i.requested_goal_steps,
            allow_purchased_child_jobs: false,
            private_terms: &terms,
            private_corpus: &corpus,
        };
        Ok(Paid::check_request_preflight(
            &tx,
            &params,
            &net,
            self.live_imd_policy(i.via_tor),
            Utc::now(),
        )
        .await?)
    }

    pub async fn imd_request_paid_quote(
        &self,
        i: ImdQuoteInput,
    ) -> Result<ImdPreparedQuote, ServiceError> {
        let c = self.live_imd_ctx(i.via_tor, true)?;
        Journal::expire_stale_quoted_entries(&c.dir, unix_now_u64())?;
        let store = c.store();
        let (payer, (net, tx)) = (c.payer(&store)?, c.paid_tx()?);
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
        Ok(Paid::request_quote(
            &c.dir,
            &store,
            &tx,
            &params,
            &net,
            self.live_imd_policy(i.via_tor),
            Utc::now(),
        )
        .await?)
    }

    pub async fn imd_submit_approved_quote(
        &self,
        i: ImdSubmitQuoteInput,
        presence: &PresenceEvidence,
    ) -> Result<ImdOrderStatusSummary, ServiceError> {
        let live = self.live_imd_policy(i.via_tor);
        self.verify_imd_presence(
            presence,
            i.expected_service_generation,
            i.expected_policy_epoch,
        )?;
        let (now, exp) = (unix_now_u64(), i.prepared.review.expires_at);
        if exp < MIN_VALID_UNIX_SECS as u64 || exp <= now {
            return Err(ImdPaidFlowError::QuoteExpired.into());
        }
        let c = self.live_imd_ctx(i.via_tor, true)?;
        Journal::expire_stale_quoted_entries(&c.dir, now)?;
        let ((net, http), store) = (c.paid_tx()?, c.store());
        let (key, rpc) = (
            c.signing_key(&store, &i.prepared.review.payer)?,
            c.rpc(i.rpc_url_override.as_deref())?,
        );
        let ctx = pf::ApprovedSubmitContext {
            data_dir: &c.dir,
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

    pub fn imd_dismiss_proposal(
        &self,
        proposal_id: &str,
        reason: &str,
    ) -> Result<Vec<ImdRequestProposal>, ServiceError> {
        let c = self.live_imd_ctx(false, true)?;
        Proposals::dismiss(&c.dir, proposal_id, reason)?;
        Ok(Proposals::load_all(&c.dir)?)
    }

    pub async fn imd_reconcile_order(
        &self,
        op_id: &str,
        via_tor: bool,
    ) -> Result<ImdOrderStatusSummary, ServiceError> {
        let c = self.live_imd_ctx(via_tor, true)?;
        let (net, tx) = c.paid_tx()?;
        let live = self.live_imd_policy(via_tor);
        let entry = Paid::reconcile_operation_remote(
            &c.dir,
            &c.store(),
            &tx,
            op_id,
            &net,
            live,
            Utc::now(),
        )
        .await?;
        Ok(Paid::sanitized_order_summary(&entry))
    }

    pub async fn imd_recover_orders_by_payer(&self, via_tor: bool) -> Result<usize, ServiceError> {
        let c = self.live_imd_ctx(via_tor, true)?;
        let (payer, (net, tx)) = (c.payer(&c.store())?, c.paid_tx()?);
        Ok(Paid::recover_orders_by_payer_remote(
            &c.dir,
            &tx,
            &payer,
            &net,
            self.live_imd_policy(via_tor),
            Utc::now(),
        )
        .await?)
    }
}
