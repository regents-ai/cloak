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
    ImdJournalError, ImdJournalState, ImdOperationJournal, ImdTokenSpendPolicy, OrderPaymentTrack,
};
use cloak_core::imd::models::{
    ImdCapabilityMatrix, ImdRoute, ImdWatchEntry, MIN_VALID_UNIX_SECS, parse_imd_lookup,
};
use cloak_core::imd::paid_flow::{
    ApprovedSubmitContext, ApprovedSubmitParams, ImdOrderStatusSummary, ImdPaidController,
    ImdPaidFlowError, ImdPreparedQuote, ImdProposalStore, ImdRemotePreflightResult,
    ImdRequestProposal, PreflightCheckParams, QuoteRequestParams, ReqwestImdPaidTransport,
};
use cloak_core::imd::wallet::{
    IMD_WALLET_AAD, ImdLocalWalletStatus, ImdOnChainWalletStatus, ImdPermit2ApproveParams,
    ImdPermit2TxReceipt, ImdWalletCustody, ImdWalletError, ReqwestImdEvmRpcTransport,
    fetch_mainnet_imd_status, send_bounded_imd_permit2_approve,
};
use cloak_core::imd::{
    CachedImdSnapshot, ImdActionGraph, ImdActionGraphNode, ImdController, ImdDraftCheckReply,
    ImdInspectReply, ImdMcpContext, ImdPolicyInput, REMOTE_MCP_IMD_PROPOSE_TOOLS,
    REMOTE_MCP_IMD_READ_TOOLS, dispatch_imd_mcp_tool,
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
    let (whole, fraction) = clean.split_once('.').unwrap_or((&clean, ""));
    let scale = usize::from(decimals);
    if (whole.is_empty() && fraction.is_empty())
        || fraction.len() > scale
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let atomic = format!("{whole}{fraction:0<scale$}");
    Some(u256_to_decimal(&parse_u256_be(&atomic).ok()?))
}

pub fn imd_compare_atomic(lhs: &str, rhs: &str) -> Ordering {
    let lhs = lhs.trim().trim_start_matches('0');
    let rhs = rhs.trim().trim_start_matches('0');
    lhs.len().cmp(&rhs.len()).then_with(|| lhs.cmp(rhs))
}

pub fn imd_format_atomic_display(
    atomic: &str,
    decimals: u8,
    symbol: &str,
    grouped: bool,
) -> String {
    let digits = atomic.trim();
    let mut display = String::new();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        display.push_str(atomic);
    } else {
        let scale = usize::from(decimals);
        let width = scale + 1;
        let digits = digits.trim_start_matches('0');
        let padded = format!("{digits:0>width$}");
        let (whole, fraction) = padded.split_at(padded.len() - scale);
        for (index, digit) in whole.char_indices() {
            if grouped && index > 0 && (whole.len() - index).is_multiple_of(3) {
                display.push(',');
            }
            display.push(digit);
        }
        let fraction = fraction[..fraction.len().min(6)].trim_end_matches('0');
        if !fraction.is_empty() {
            display.push('.');
            display.push_str(fraction);
        }
    }
    if !symbol.is_empty() {
        display.push(' ');
        display.push_str(symbol);
    }
    display
}

pub fn imd_parse_watch_batch(raw: &str) -> Option<Vec<ImdRoute>> {
    let tokens = raw
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|s| !s.is_empty());
    let mut routes = Vec::new();
    for (index, token) in tokens.enumerate() {
        if index >= 50 {
            return None;
        }
        let route @ (ImdRoute::Wallet(_) | ImdRoute::Worker(_)) = parse_imd_lookup(token)? else {
            return None;
        };
        if !routes.contains(&route) {
            routes.push(route);
        }
    }
    (!routes.is_empty()).then_some(routes)
}

fn rate_limited(seconds: u64, until: &str) -> ServiceError {
    ServiceError::Runtime(format!(
        "IMD paused requests. Retry after {seconds}s (until {until})."
    ))
}

impl From<ImdClientError> for ServiceError {
    fn from(error: ImdClientError) -> Self {
        match error {
            ImdClientError::RateLimited {
                retry_after_secs,
                retry_after_rfc3339,
            } => rate_limited(retry_after_secs, &retry_after_rfc3339),
            ImdClientError::Blocked(_) | ImdClientError::PolicyChanged => {
                Self::ExecutionBlocked(error.to_string())
            }
            _ => Self::Runtime(error.to_string()),
        }
    }
}

impl From<ImdJournalError> for ServiceError {
    fn from(error: ImdJournalError) -> Self {
        match error {
            ImdJournalError::Storage(_) => Self::Runtime(error.to_string()),
            _ => Self::ExecutionBlocked(error.to_string()),
        }
    }
}

impl From<ImdWalletError> for ServiceError {
    fn from(error: ImdWalletError) -> Self {
        match error {
            ImdWalletError::Journal(e) => e.into(),
            ImdWalletError::Rpc(_) | ImdWalletError::Storage(_) => Self::Runtime(error.to_string()),
            _ => Self::ExecutionBlocked(error.to_string()),
        }
    }
}

impl From<ImdPaidFlowError> for ServiceError {
    fn from(error: ImdPaidFlowError) -> Self {
        match error {
            ImdPaidFlowError::RateLimited {
                retry_after_secs,
                retry_after_rfc3339,
            } => rate_limited(retry_after_secs, &retry_after_rfc3339),
            ImdPaidFlowError::Wallet(e) => e.into(),
            ImdPaidFlowError::Journal(e) => e.into(),
            ImdPaidFlowError::MissingBearerSecret(_) => Self::ExecutionBlocked(
                "The saved IMD order credential is unavailable on this device.".into(),
            ),
            ImdPaidFlowError::Http { .. }
            | ImdPaidFlowError::Incompatible(_)
            | ImdPaidFlowError::Unreachable(_)
            | ImdPaidFlowError::Storage(_) => Self::Runtime(error.to_string()),
            _ => Self::ExecutionBlocked(error.to_string()),
        }
    }
}

const PRIVATE_JSON_LIMIT: u64 = 1_048_576;
const MARKDOWN_LIMIT: u64 = 131_072;

fn read_json<T: DeserializeOwned + Default>(
    path: &Path,
    limit: u64,
    label: &str,
) -> Result<T, String> {
    // The bounded reader rejects symlinks on every component and verifies the opened file.
    match read_bounded_regular_file_if_present(path, limit, label) {
        Ok(None) => Ok(T::default()),
        Ok(Some(bytes)) => {
            serde_json::from_slice(&bytes).map_err(|e| format!("Could not read {label}. {e}"))
        }
        Err(e) => Err(format!("Could not read {label}. {e}")),
    }
}

fn append_terms(terms: &mut Vec<String>, value: &Value) {
    match value {
        Value::String(raw) => terms.extend(PrivacyShieldPolicy::parse_private_terms(raw)),
        Value::Array(items) => {
            for raw in items.iter().filter_map(Value::as_str) {
                terms.extend(PrivacyShieldPolicy::parse_private_terms(raw));
            }
        }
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
        for key in ["privateWords", "private_words"] {
            append_terms(terms, &root[key]);
        }
        let Some(projects) = root.as_array().or_else(|| root["projects"].as_array()) else {
            continue;
        };
        for project in projects {
            for key in ["privateTerms", "private_terms"] {
                append_terms(terms, &project[key]);
            }
            let name = project["name"].as_str().unwrap_or("Untitled");
            for key in ["localNotes", "local_notes"] {
                if let Some(note) = project[key]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    docs.entry(format!("Project note: {name}"))
                        .and_modify(|text| text.push('\n'))
                        .or_default()
                        .push_str(note);
                }
            }
        }
    }
}

fn add_markdown(dir: &Path, relative: &str, label: String, docs: &mut BTreeMap<String, String>) {
    if let Ok(Some(bytes)) =
        read_bounded_regular_file_if_present(&dir.join(relative), MARKDOWN_LIMIT, relative)
        && let Ok(body) = String::from_utf8(bytes)
        && !body.trim().is_empty()
    {
        docs.insert(label, body);
    }
}

fn safe_library_paths(dir: &Path) -> bool {
    [
        "local-rag.sqlite3",
        "local-rag.sqlite3-wal",
        "local-rag.sqlite3-shm",
        "local-rag.sqlite3-journal",
    ]
    .iter()
    .all(|name| reject_symlink_path(&dir.join(name)).is_ok())
}

// The core index opener initializes its schema and changes permissions. A host attached
// read-only must only be searched, even when its library is the sole available index.
fn read_library_hits(path: &Path, probe: &str) -> rusqlite::Result<Vec<(String, String)>> {
    use rusqlite::{Connection, OpenFlags};

    let query = extract_overlap_probe_query(probe);
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let terms = query
        .split_whitespace()
        .map(|term| format!("\"{term}\""))
        .collect::<Vec<_>>()
        .join(" OR ");
    // SQLite's NOFOLLOW also rejects the two macOS system links allowed by core.
    #[cfg(target_os = "macos")]
    let path = match path.strip_prefix("/") {
        Ok(rest) if rest.starts_with("tmp") || rest.starts_with("var") => {
            Path::new("/private").join(rest)
        }
        _ => path.to_owned(),
    };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let db = if path.with_file_name("local-rag.sqlite3-wal").is_file() {
        // A live library may have committed entries in the write-ahead log.
        Connection::open_with_flags(path, flags)?
    } else {
        // A closed WAL database otherwise creates empty -wal and -shm files even on a read.
        let filename = path
            .to_str()
            .ok_or_else(|| rusqlite::Error::InvalidPath(path.to_path_buf()))?;
        let escaped = filename
            .replace('%', "%25")
            .replace('?', "%3f")
            .replace('#', "%23");
        Connection::open_with_flags(
            format!("file:{escaped}?immutable=1"),
            flags | OpenFlags::SQLITE_OPEN_URI,
        )?
    };
    let mut stmt = db.prepare(
        "SELECT c.relative_path, substr(c.content, 1, 131072)
         FROM chunks_fts JOIN chunks c ON c.id = chunks_fts.rowid
         WHERE chunks_fts MATCH ?1 ORDER BY bm25(chunks_fts, 2.5, 2.0, 1.5, 1.5, 1.0) LIMIT 12",
    )?;
    stmt.query_map([terms], |row| {
        let path: String = row.get(0)?;
        Ok((format!("Library: {path}"), row.get(1)?))
    })?
    .collect()
}

fn collect_imd_private_context(
    data_dir: &Path,
    readonly_host_dir: Option<&Path>,
    probe_text: &str,
) -> (Vec<String>, Vec<(String, String)>) {
    let mut terms = Vec::new();
    let mut docs = BTreeMap::new();
    let host = readonly_host_dir.filter(|dir| *dir != data_dir);
    for dir in std::iter::once(data_dir).chain(host) {
        collect_project_context(dir, &mut terms, &mut docs);
        for file in ["USER.md", "MEMORY.md"] {
            if dir == data_dir {
                add_markdown(dir, file, format!("Local {file}"), &mut docs);
            } else {
                add_markdown(dir, file, format!("Host {file}"), &mut docs);
                let rel = format!("memory/{file}");
                add_markdown(dir, &rel, format!("Host {rel}"), &mut docs);
            }
        }
    }
    let mut seen = BTreeSet::new();
    terms.retain(|term| seen.insert(term.to_lowercase()));

    // The shared collector opens these paths itself. Never let it follow a redirected
    // memory file or library. Keep the remaining verified documents available.
    let memory_files = [
        "memory/USER.md",
        "memory/MEMORY.md",
        "local-memory/USER.md",
        "local-memory/MEMORY.md",
    ];
    let memory_safe = |dir: &Path| {
        memory_files
            .iter()
            .all(|name| reject_symlink_path(&dir.join(name)).is_ok())
    };
    let local_library = data_dir.join("local-rag.sqlite3");
    let library_safe = safe_library_paths(data_dir);
    let mut corpus = if memory_safe(data_dir) && library_safe {
        let extra_docs: Vec<_> = docs.into_iter().collect();
        collect_private_corpus_from_data_dir(data_dir, probe_text, &extra_docs)
    } else {
        for file in memory_files {
            add_markdown(data_dir, file, file.into(), &mut docs);
        }
        if library_safe
            && local_library.is_file()
            && let Ok(hits) = read_library_hits(&local_library, probe_text)
        {
            docs.extend(hits);
        }
        docs.into_iter().collect()
    };
    if let Some(host) = host
        && !local_library.is_file()
        && safe_library_paths(host)
        && host.join("local-rag.sqlite3").is_file()
    {
        let mut labels: BTreeSet<_> = corpus.iter().map(|(label, _)| label.clone()).collect();
        let mut extra = if memory_safe(host) {
            // An empty probe asks core for memory only, without opening the writable index.
            collect_private_corpus_from_data_dir(host, "", &[])
        } else {
            Vec::new()
        };
        if let Ok(hits) = read_library_hits(&host.join("local-rag.sqlite3"), probe_text) {
            extra.extend(hits);
        }
        corpus.extend(
            extra
                .into_iter()
                .filter(|(label, _)| labels.insert(label.clone())),
        );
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
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if dir == root && meta.is_dir() {
                // Core places each deliverable one level below quarantine, under its job ID.
                scan(root, &path, items);
            } else if meta.is_file()
                && let Ok(relative) = path.strip_prefix(root)
            {
                items.insert(relative.to_string_lossy().into_owned(), meta.len());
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

// Wallet custody's normal status read takes a writable lock and can reseal the wallet.
// Read legacy local envelopes in memory, just as the read-only chat importer does.
fn read_wallet_bytes(store: &SecretStore, sealed: &[u8]) -> Result<Vec<u8>, ImdWalletError> {
    #[cfg(not(windows))]
    {
        use chacha20poly1305::{
            ChaCha20Poly1305, KeyInit, Nonce,
            aead::{Aead, Payload},
        };
        use cloak_core::storage::SecretBacking;

        let key_path = store.legacy_local_key_path();
        reject_symlink_path(&key_path)?;
        if key_path.try_exists()? {
            // Even a keyring lookup can retire a matching legacy key on disk.
            if SecretStore::envelope_backing(sealed) != Some(SecretBacking::LocalKeyFile) {
                return Err(ImdWalletError::Storage(
                    "Cannot verify the wallet while legacy key migration is pending.".into(),
                ));
            }
            let invalid = || ImdWalletError::CorruptedWallet("Invalid sealed wallet.".into());
            let nonce = sealed.get(8..20).ok_or_else(invalid)?;
            let mut key = read_bounded_regular_file_if_present(&key_path, 32, "local key")?
                .ok_or_else(invalid)?;
            let cipher = ChaCha20Poly1305::new_from_slice(&key);
            wipe_bytes(&mut key);
            return cipher
                .map_err(|_| invalid())?
                .decrypt(
                    Nonce::from_slice(nonce),
                    Payload {
                        msg: &sealed[20..],
                        aad: IMD_WALLET_AAD,
                    },
                )
                .map_err(|_| invalid());
        }
    }
    store
        .unprotect(sealed, IMD_WALLET_AAD)
        .map_err(|e| ImdWalletError::CorruptedWallet(e.to_string()))
}

fn read_wallet_status(data_dir: &Path) -> Result<ImdLocalWalletStatus, ImdWalletError> {
    let store = SecretStore::new(data_dir);
    let path = ImdWalletCustody::wallet_seal_path(data_dir);
    let Some(sealed) = read_bounded_regular_file_if_present(&path, 64 * 1024, "IMD wallet")? else {
        return Ok(ImdLocalWalletStatus {
            configured: false,
            address: None,
            backing: store.backing_status(),
        });
    };
    let bytes = read_wallet_bytes(&store, &sealed)?;
    let invalid = || ImdWalletError::CorruptedWallet("Invalid wallet key.".into());
    let key = String::from_utf8(bytes).map_err(|e| {
        wipe_bytes(&mut e.into_bytes());
        invalid()
    })?;
    let text = key.trim();
    let hex = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        wipe_bytes(&mut key.into_bytes());
        return Err(invalid());
    }
    // The signer takes ownership of the string and wipes it on drop.
    let signer = EvmSecp256k1Signer::from_private_key_hex(key).map_err(|_| invalid())?;
    let backing = SecretStore::envelope_backing(&sealed).ok_or_else(invalid)?;
    Ok(ImdLocalWalletStatus {
        configured: true,
        address: Some(signer.payer_address().to_owned()),
        backing: SecretBackingStatus::from_backing(backing),
    })
}

// Core's graph builder reopens the wallet and runs watchlist recovery. Derive its five
// actions from a single set of read-only results, including when a store is damaged.
fn snapshot_graph(
    capabilities: &ImdCapabilityMatrix,
    watches: &[ImdWatchEntry],
    watch_error: bool,
    wallet: Option<&ImdLocalWalletStatus>,
    policy: Option<&ImdTokenSpendPolicy>,
    proposals: &[ImdRequestProposal],
    uncertain_order_count: usize,
) -> ImdActionGraph {
    let network_ready = capabilities.public_reads_allowed;
    let network_status = if network_ready { "ready" } else { "cachedOnly" };
    let network_reason = capabilities
        .blocked_reason
        .as_deref()
        .unwrap_or("Public IMD reads are enabled.");
    let local_wallet_configured = wallet.is_some_and(|w| w.configured);
    let spend_policy_configured =
        policy.is_some_and(|p| !p.rules.is_empty() && !p.allowed_recipients.is_empty());
    let watched_wallets_count = watches.iter().filter(|w| w.kind == "wallet").count();
    let watched_seats_count = watches.iter().filter(|w| w.kind == "seat").count();
    let node = |action: &str, status: &str, reason: &str, next_step: &str, tool: Option<&str>| {
        ImdActionGraphNode {
            action: action.into(),
            status: status.into(),
            reason: reason.into(),
            next_step: next_step.into(),
            mcp_tool: tool.map(str::to_owned),
        }
    };
    let watch = if watch_error {
        node(
            "watch_portfolio",
            "blocked",
            "The IMD watchlist or cache could not be read.",
            "Check the saved files before editing your watchlist.",
            None,
        )
    } else if watched_wallets_count + watched_seats_count == 0 {
        node(
            "watch_portfolio",
            "needsSetup",
            "You have no watched wallets or seats.",
            "Add a public wallet address or seat ID.",
            Some("cloak_imd_get_worker"),
        )
    } else {
        node(
            "watch_portfolio",
            network_status,
            "Your watchlist is available.",
            if network_ready {
                "Inspect a watched wallet or seat."
            } else {
                network_reason
            },
            Some("cloak_imd_get_worker"),
        )
    };
    let (status, reason, next_step, tool) = if wallet.is_none() || policy.is_none() {
        (
            "blocked",
            "The IMD wallet or payment history could not be read.",
            "Check wallet access and your backup.",
            None,
        )
    } else if !local_wallet_configured {
        (
            "needsSetup",
            "You need a requester wallet.",
            "Create an IMD wallet and fund it with IMD and ETH.",
            None,
        )
    } else if uncertain_order_count > 0 {
        (
            "blocked",
            "A payment still needs confirmation.",
            "Reconcile the order before paying again.",
            Some("cloak_imd_reconcile_order"),
        )
    } else if !spend_policy_configured {
        (
            "needsSetup",
            "Spending limits are missing.",
            "Set a recipient and spending limits.",
            None,
        )
    } else if !network_ready {
        (
            "blocked",
            network_reason,
            "Check your connection settings.",
            None,
        )
    } else {
        (
            "ready",
            "Your wallet and spending limits are set.",
            "Review the quote and approve the payment.",
            Some("cloak_imd_propose_request"),
        )
    };
    ImdActionGraph {
        network_ready,
        local_wallet_configured,
        wallet_corrupted: wallet.is_none(),
        spend_policy_configured,
        journal_corrupted: policy.is_none(),
        watched_wallets_count,
        watched_seats_count,
        pending_proposal_count: proposals.iter().filter(|p| !p.state.is_terminal()).count(),
        uncertain_order_count,
        canonical_pay_to: IMD_CANONICAL_PAY_TO.into(),
        ownership_boundary:
            "You can hire workers without a seat. Keep seat NFTs in your external wallet.".into(),
        actions: vec![
            watch,
            node(
                "inspect_public_swarm",
                network_status,
                network_reason,
                if network_ready {
                    "Browse workers and recent activity."
                } else {
                    "View saved snapshots."
                },
                Some("cloak_imd_list_workers"),
            ),
            node(
                "draft_and_propose_request",
                "ready",
                "You can check drafts locally without a wallet.",
                "Check your brief before proposing a request.",
                Some("cloak_imd_propose_request"),
            ),
            node("human_paid_checkout", status, reason, next_step, tool),
            node(
                "owner_seat_controls",
                "externalOnly",
                "Seat controls stay with your external wallet.",
                "Manage seats on explorer.imd.fun.",
                None,
            ),
        ],
    }
}

struct LiveImdContext {
    data_dir: PathBuf,
    readonly_host_dir: Option<PathBuf>,
    policy_input: ImdPolicyInput,
    service_generation: u64,
    policy_epoch: u64,
}

impl LiveImdContext {
    fn private_context(
        &self,
        brief: &str,
        url: Option<&str>,
    ) -> (Vec<String>, Vec<(String, String)>) {
        let probe = format!("{brief}\n{}", url.unwrap_or_default());
        collect_imd_private_context(&self.data_dir, self.readonly_host_dir.as_deref(), &probe)
    }

    fn allowed_policy(&self) -> Result<ImdNetworkPolicy, ServiceError> {
        let net = self.policy_input.to_network_policy();
        net.check_allowed()?;
        Ok(net)
    }

    fn paid_transport(&self) -> Result<ReqwestImdPaidTransport, ServiceError> {
        let policy = &self.policy_input;
        Ok(ReqwestImdPaidTransport::new(
            policy.via_tor,
            policy.tor_socks_proxy.clone(),
        )?)
    }

    fn rpc_transport(
        &self,
        rpc_url: Option<&str>,
    ) -> Result<ReqwestImdEvmRpcTransport, ServiceError> {
        let policy = &self.policy_input;
        Ok(ReqwestImdEvmRpcTransport::new(
            IMD_MAINNET_CHAIN_ID,
            rpc_url,
            policy.via_tor,
            policy.tor_socks_proxy.clone(),
        )?)
    }

    fn payer(&self, store: &SecretStore) -> Result<String, ServiceError> {
        ImdWalletCustody::wallet_status(&self.data_dir, store)?
            .address
            .ok_or_else(|| ImdWalletError::WalletNotConfigured.into())
    }

    fn signing_key(
        &self,
        store: &SecretStore,
        payer: &str,
    ) -> Result<WalletSigningKey, ServiceError> {
        let (address, key) = ImdWalletCustody::load_signing_key(&self.data_dir, store)?
            .ok_or(ImdWalletError::WalletNotConfigured)?;
        if !address.eq_ignore_ascii_case(payer.trim()) {
            return Err(ServiceError::ExecutionBlocked(
                "The IMD wallet does not match the reviewed payer.".into(),
            ));
        }
        Ok(key)
    }
}

impl DesktopService {
    fn live_imd_context(
        &self,
        via_tor: bool,
        require_unlocked: bool,
    ) -> Result<LiveImdContext, ServiceError> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if require_unlocked {
            g.require_wallet_unlocked()?;
        }
        let data_dir = g
            .db_path
            .parent()
            .unwrap_or(&g.workspace_agent.workspace_root)
            .to_path_buf();
        let readonly_host_dir = g.readonly_host_dir.clone();
        let security_profile = if g.meta.locked {
            SecurityProfile::LocalOnly
        } else {
            wire_to_profile(&g.meta.security_profile)
        };
        let offline_session_enforced = g.meta.locked || g.meta.offline_session_enforced;
        let tor_available = !g.meta.locked && g.meta.tor_available;
        let service_generation = g.meta.service_generation;
        let policy_epoch = g.meta.policy_epoch;
        drop(g);

        let tor_socks_proxy =
            discover_live_tor_proxy(&data_dir, readonly_host_dir.as_deref(), tor_available);
        Ok(LiveImdContext {
            data_dir,
            readonly_host_dir,
            policy_input: ImdPolicyInput {
                security_profile,
                offline_session_enforced,
                via_tor,
                tor_socks_proxy,
            },
            service_generation,
            policy_epoch,
        })
    }

    fn live_imd_network_policy(
        &self,
        via_tor: bool,
    ) -> impl Fn() -> ImdNetworkPolicy + Send + Sync + 'static {
        let service = self.clone();
        // A lock and unlock between checks may restore the same connection settings.
        let (generation, epoch) = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            (g.meta.service_generation, g.meta.policy_epoch)
        };
        move || match service.live_imd_context(via_tor, true) {
            Ok(ctx) if (ctx.service_generation, ctx.policy_epoch) == (generation, epoch) => {
                ctx.policy_input.to_network_policy()
            }
            _ => ImdNetworkPolicy {
                profile: SecurityProfile::LocalOnly,
                offline: true,
                via_tor,
                tor_ready: false,
            },
        }
    }

    fn verify_and_consume_imd_presence(
        &self,
        presence: &PresenceEvidence,
        expected_gen: u64,
        expected_epoch: u64,
    ) -> Result<(), ServiceError> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.require_wallet_unlocked()?;
        if g.meta.service_generation != expected_gen || g.meta.policy_epoch != expected_epoch {
            return Err(ServiceError::StaleRevisionOrGeneration {
                expected_rev: expected_epoch,
                got_rev: g.meta.policy_epoch,
                expected_gen,
                got_gen: g.meta.service_generation,
            });
        }
        if !g.is_presence_authorized(self.owner_principal_id, &self.device_id, presence, true) {
            return Err(ServiceError::PresenceFailed(
                "Verify your identity again to approve this IMD action.".into(),
            ));
        }
        Ok(())
    }

    /// Reads local state without recovery, lock files, wallet migration or quote expiry.
    pub fn imd_local_snapshot(&self, via_tor: bool) -> Result<ImdServiceSnapshot, ServiceError> {
        let ctx = self.live_imd_context(via_tor, false)?;
        let dir = &ctx.data_dir;
        let imd = dir.join("imd");
        let watchlist = read_json::<Vec<ImdWatchEntry>>(
            &imd.join("watchlist.json"),
            PRIVATE_JSON_LIMIT,
            "IMD watchlist",
        );
        let cache = read_json::<CacheFile>(&imd.join("cache.json"), 64 * 1024 * 1024, "IMD cache");
        let watchlist_load_error = watchlist
            .as_ref()
            .err()
            .or_else(|| cache.as_ref().err())
            .cloned();
        let watchlist = watchlist.unwrap_or_default();
        let cached_pages = cache.unwrap_or_default().pages;

        let wallet = read_wallet_status(dir);
        let wallet_load_error = wallet.as_ref().err().map(ToString::to_string);
        let wallet_status = wallet.ok();

        // Both core JSON store loaders write backups on decode errors.
        let journal = read_json::<ImdJournalState>(
            &ImdOperationJournal::journal_path(dir),
            16 * 1024 * 1024,
            "IMD payment journal",
        );
        let journal_load_error = journal.as_ref().err().cloned();
        let (policy, orders) = match journal {
            Ok(state) => (
                Some(state.policy),
                state
                    .entries
                    .iter()
                    .map(ImdPaidController::sanitized_order_summary)
                    .collect::<Vec<_>>(),
            ),
            Err(_) => (None, Vec::new()),
        };
        let uncertain_order_count = orders
            .iter()
            .filter(|order| {
                matches!(
                    order.payment_track,
                    OrderPaymentTrack::SignedPending | OrderPaymentTrack::Uncertain { .. }
                )
            })
            .count();
        let proposals = read_json::<ProposalFile>(
            &ImdProposalStore::proposals_path(dir),
            4 * 1024 * 1024,
            "IMD proposals",
        );
        let proposals_load_error = proposals.as_ref().err().cloned();
        let proposals = proposals.unwrap_or_default().proposals;
        let network = ctx.policy_input.to_network_policy();
        let capabilities = network.capabilities(None, &[]);
        let action_graph = snapshot_graph(
            &capabilities,
            &watchlist,
            watchlist_load_error.is_some(),
            wallet_status.as_ref(),
            policy.as_ref(),
            &proposals,
            uncertain_order_count,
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
            has_uncertain_orders: uncertain_order_count > 0,
            journal_load_error,
            proposals,
            proposals_load_error,
            capabilities,
            action_graph,
            tor_endpoint_ready: network.tor_ready,
            service_generation: ctx.service_generation,
            policy_epoch: ctx.policy_epoch,
        })
    }

    pub fn imd_add_watch_target(
        &self,
        raw_input: &str,
        label: Option<&str>,
    ) -> Result<Vec<ImdWatchEntry>, ServiceError> {
        let ctx = self.live_imd_context(false, true)?;
        ImdController::add_watch_target(&ctx.data_dir, raw_input, label)
            .map_err(ServiceError::ExecutionBlocked)
    }

    pub fn imd_remove_watch_target(
        &self,
        kind: &str,
        value: &str,
    ) -> Result<Vec<ImdWatchEntry>, ServiceError> {
        let ctx = self.live_imd_context(false, true)?;
        ImdController::remove_watch_target(&ctx.data_dir, kind, value)
            .map_err(ServiceError::Runtime)
    }

    pub fn imd_check_draft_disclosure(
        &self,
        output_kind: &str,
        brief: &str,
        public_source_url: Option<&str>,
    ) -> Result<ImdDraftCheckReply, ServiceError> {
        let ctx = self.live_imd_context(false, true)?;
        let (terms, corpus) = ctx.private_context(brief, public_source_url);
        ImdController::check_draft_disclosure(
            output_kind,
            brief,
            public_source_url,
            &terms,
            &corpus,
        )
        .map_err(ServiceError::ExecutionBlocked)
    }

    pub async fn imd_inspect_route(
        &self,
        route: ImdRoute,
        via_tor: bool,
        request_id: Option<String>,
    ) -> Result<ImdInspectReply, ServiceError> {
        let ctx = self.live_imd_context(via_tor, true)?;
        Ok(ImdController::inspect_or_cached_live(
            &ctx.data_dir,
            &route,
            &ctx.policy_input,
            self.live_imd_network_policy(via_tor),
            request_id.as_deref(),
        )
        .await?)
    }

    pub fn imd_create_wallet(&self) -> Result<ImdLocalWalletStatus, ServiceError> {
        let ctx = self.live_imd_context(false, true)?;
        Ok(ImdWalletCustody::create_dedicated_wallet(
            &ctx.data_dir,
            &SecretStore::new(&ctx.data_dir),
        )?)
    }

    pub fn imd_save_spend_policy(
        &self,
        input: ImdSpendPolicyInput,
    ) -> Result<ImdTokenSpendPolicy, ServiceError> {
        let ctx = self.live_imd_context(false, true)?;
        let recipient = input.recipient.trim();
        if recipient.is_empty() {
            return Err(ServiceError::ExecutionBlocked(
                "Enter the IMD recipient address.".into(),
            ));
        }
        let mut policy = ImdTokenSpendPolicy::with_mainnet_imd_caps(
            recipient,
            &input.per_request_cap_atomic,
            &input.cumulative_cap_atomic,
        )?;
        policy.mainnet_opt_in_required = input.mainnet_opt_in_required;
        Ok(ImdOperationJournal::set_policy(&ctx.data_dir, policy)?.policy)
    }

    pub async fn imd_fetch_onchain_status(
        &self,
        via_tor: bool,
        rpc_url_override: Option<String>,
    ) -> Result<ImdOnChainWalletStatus, ServiceError> {
        let ctx = self.live_imd_context(via_tor, true)?;
        let net = ctx.allowed_policy()?;
        let payer = ctx.payer(&SecretStore::new(&ctx.data_dir))?;
        let rpc = ctx.rpc_transport(rpc_url_override.as_deref())?;
        Ok(
            fetch_mainnet_imd_status(&rpc, &payer, &net, self.live_imd_network_policy(via_tor))
                .await?,
        )
    }

    pub async fn imd_approve_permit2(
        &self,
        input: ImdPermit2Input,
        presence: &PresenceEvidence,
    ) -> Result<ImdPermit2TxReceipt, ServiceError> {
        let live = self.live_imd_network_policy(input.via_tor);
        self.verify_and_consume_imd_presence(
            presence,
            input.expected_service_generation,
            input.expected_policy_epoch,
        )?;
        let ctx = self.live_imd_context(input.via_tor, true)?;
        let net = ctx.allowed_policy()?;
        let rpc = ctx.rpc_transport(input.rpc_url_override.as_deref())?;
        let now_secs = u64::try_from(Utc::now().timestamp()).unwrap_or(0);
        let _ = ImdOperationJournal::expire_stale_quoted_entries(&ctx.data_dir, now_secs);
        let key = ctx.signing_key(&SecretStore::new(&ctx.data_dir), &input.expected_payer)?;
        let params = ImdPermit2ApproveParams {
            chain_id: IMD_MAINNET_CHAIN_ID,
            token_address: IMD_MAINNET_TOKEN.into(),
            expected_payer: input.expected_payer,
            amount_atomic: input.amount_atomic,
            mainnet_opt_in: input.mainnet_opt_in,
        };
        Ok(
            send_bounded_imd_permit2_approve(&ctx.data_dir, &rpc, &key, &params, &net, live)
                .await?,
        )
    }

    pub async fn imd_run_remote_preflight(
        &self,
        input: ImdPreflightInput,
    ) -> Result<ImdRemotePreflightResult, ServiceError> {
        let ctx = self.live_imd_context(input.via_tor, true)?;
        let net = ctx.allowed_policy()?;
        let (terms, corpus) = ctx.private_context(&input.brief, input.public_source_url.as_deref());
        let transport = ctx.paid_transport()?;
        let params = PreflightCheckParams {
            output_kind: &input.output_kind,
            brief: &input.brief,
            public_source_url: input.public_source_url.as_deref(),
            draft_check_token: &input.draft_check_token,
            requested_goal_steps: input.requested_goal_steps,
            allow_purchased_child_jobs: false,
            private_terms: &terms,
            private_corpus: &corpus,
        };
        Ok(ImdPaidController::check_request_preflight(
            &transport,
            &params,
            &net,
            self.live_imd_network_policy(input.via_tor),
            Utc::now(),
        )
        .await?)
    }

    pub async fn imd_request_paid_quote(
        &self,
        input: ImdQuoteInput,
    ) -> Result<ImdPreparedQuote, ServiceError> {
        let ctx = self.live_imd_context(input.via_tor, true)?;
        let now_secs = u64::try_from(Utc::now().timestamp()).unwrap_or(0);
        ImdOperationJournal::expire_stale_quoted_entries(&ctx.data_dir, now_secs)?;
        let store = SecretStore::new(&ctx.data_dir);
        let payer = ctx.payer(&store)?;
        let net = ctx.allowed_policy()?;
        let transport = ctx.paid_transport()?;
        let params = QuoteRequestParams {
            output_kind: &input.output_kind,
            brief: &input.brief,
            public_source_url: input.public_source_url.as_deref(),
            normalized_input_hash: &input.normalized_input_hash,
            payer_address: &payer,
            requested_goal_steps: input.requested_goal_steps,
            allow_purchased_child_jobs: false,
            mainnet_opt_in: input.mainnet_opt_in,
        };
        Ok(ImdPaidController::request_quote(
            &ctx.data_dir,
            &store,
            &transport,
            &params,
            &net,
            self.live_imd_network_policy(input.via_tor),
            Utc::now(),
        )
        .await?)
    }

    pub async fn imd_submit_approved_quote(
        &self,
        input: ImdSubmitQuoteInput,
        presence: &PresenceEvidence,
    ) -> Result<ImdOrderStatusSummary, ServiceError> {
        let live = self.live_imd_network_policy(input.via_tor);
        self.verify_and_consume_imd_presence(
            presence,
            input.expected_service_generation,
            input.expected_policy_epoch,
        )?;
        let expires_at = input.prepared.review.expires_at;
        let now_secs = u64::try_from(Utc::now().timestamp()).unwrap_or(0);
        if expires_at < MIN_VALID_UNIX_SECS as u64 || expires_at <= now_secs {
            return Err(ImdPaidFlowError::QuoteExpired.into());
        }
        let ctx = self.live_imd_context(input.via_tor, true)?;
        ImdOperationJournal::expire_stale_quoted_entries(&ctx.data_dir, now_secs)?;
        let net = ctx.allowed_policy()?;
        let store = SecretStore::new(&ctx.data_dir);
        let key = ctx.signing_key(&store, &input.prepared.review.payer)?;
        let http = ctx.paid_transport()?;
        let rpc = ctx.rpc_transport(input.rpc_url_override.as_deref())?;
        let submit = ApprovedSubmitContext {
            data_dir: &ctx.data_dir,
            secret_store: &store,
            http_transport: &http,
            rpc_transport: &rpc,
            wallet_key: &key,
            initial_policy: &net,
        };
        let params = ApprovedSubmitParams {
            prepared: &input.prepared,
            expected_reviewed_payload_hash: &input.expected_reviewed_payload_hash,
            mainnet_opt_in: input.mainnet_opt_in,
            proposal_id: input.proposal_id.as_deref(),
            now: Utc::now(),
        };
        let entry = ImdPaidController::submit_approved_quote(&submit, &params, live).await?;
        Ok(ImdPaidController::sanitized_order_summary(&entry))
    }

    pub fn imd_dismiss_proposal(
        &self,
        proposal_id: &str,
        reason: &str,
    ) -> Result<Vec<ImdRequestProposal>, ServiceError> {
        let ctx = self.live_imd_context(false, true)?;
        ImdProposalStore::dismiss(&ctx.data_dir, proposal_id, reason)?;
        Ok(ImdProposalStore::load_all(&ctx.data_dir)?)
    }

    pub async fn imd_reconcile_order(
        &self,
        operation_id: &str,
        via_tor: bool,
    ) -> Result<ImdOrderStatusSummary, ServiceError> {
        let ctx = self.live_imd_context(via_tor, true)?;
        let net = ctx.allowed_policy()?;
        let transport = ctx.paid_transport()?;
        let entry = ImdPaidController::reconcile_operation_remote(
            &ctx.data_dir,
            &SecretStore::new(&ctx.data_dir),
            &transport,
            operation_id,
            &net,
            self.live_imd_network_policy(via_tor),
            Utc::now(),
        )
        .await?;
        Ok(ImdPaidController::sanitized_order_summary(&entry))
    }

    pub async fn imd_recover_orders_by_payer(&self, via_tor: bool) -> Result<usize, ServiceError> {
        let ctx = self.live_imd_context(via_tor, true)?;
        let payer = ctx.payer(&SecretStore::new(&ctx.data_dir))?;
        let net = ctx.allowed_policy()?;
        let transport = ctx.paid_transport()?;
        Ok(ImdPaidController::recover_orders_by_payer_remote(
            &ctx.data_dir,
            &transport,
            &payer,
            &net,
            self.live_imd_network_policy(via_tor),
            Utc::now(),
        )
        .await?)
    }

    pub async fn imd_dispatch_mcp_tool(
        &self,
        tool_name: &str,
        args: &Value,
        via_tor: bool,
        is_remote: bool,
    ) -> Result<Value, (u16, &'static str, String)> {
        let ctx = self
            .live_imd_context(via_tor, true)
            .map_err(|e| (403u16, "locked", e.to_string()))?;
        if is_remote
            && !REMOTE_MCP_IMD_READ_TOOLS.contains(&tool_name)
            && !REMOTE_MCP_IMD_PROPOSE_TOOLS.contains(&tool_name)
        {
            return Err((
                403,
                "remote_tool_forbidden",
                "Remote agents can only read IMD data and propose requests.".into(),
            ));
        }
        let (terms, corpus) = ctx.private_context(
            args["brief"].as_str().unwrap_or_default(),
            args["publicSourceUrl"].as_str(),
        );
        let policy = &ctx.policy_input;
        let mcp = ImdMcpContext {
            data_dir: &ctx.data_dir,
            security_profile: policy.security_profile,
            offline: policy.offline_session_enforced,
            via_tor,
            tor_proxy: policy.tor_socks_proxy.as_deref(),
            private_terms: &terms,
            private_corpus: &corpus,
        };
        // Core MCP takes a fixed context. Revalidate it when the tool resumes after I/O.
        let mut dispatch = std::pin::pin!(dispatch_imd_mcp_tool(tool_name, args, &mcp));
        std::future::poll_fn(|cx| {
            let current = self
                .live_imd_context(via_tor, true)
                .map_err(|e| (403u16, "locked", e.to_string()))?;
            if current.service_generation != ctx.service_generation
                || current.policy_epoch != ctx.policy_epoch
                || current.policy_input != ctx.policy_input
            {
                let error = ImdClientError::PolicyChanged;
                return std::task::Poll::Ready(Err((403, error.code(), error.to_string())));
            }
            dispatch.as_mut().poll(cx)
        })
        .await
    }
}
