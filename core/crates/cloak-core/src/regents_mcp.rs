//! Live Regents Apps MCP tools (`cloak_regents_*`).
//!
//! Security boundaries:
//! - Strictly local-only (`remote_safe: false` in `DOMAIN_REGISTRY`; remote calls rejected).
//! - Live network reads reuse [`crate::regents_work::run_op`], enforcing `SecurityProfile::PrivateCloud`,
//!   `!offline_session_enforced`, Tor SOCKS5 proxy validation when `via_tor` is set, bounded 2 MiB reads,
//!   invisible smuggling-character stripping, URL allowlisting, and `PrivacyShield::detect_secrets`.
//! - `cloak_regents_propose_action` is strictly propose-only: it NEVER posts or broadcasts to any Regents
//!   service, blocks any detected secret before persisting, scans against `private_terms` and `private_corpus`,
//!   computes a deterministic RFC 8785 JCS SHA-256 effect digest, and atomically writes (`0600`, symlink-rejected,
//!   max 100 entries) to `<data_dir>/regents/mcp-proposals.json` with `approvedByHuman: false` and
//!   `biometricVerified: false`.
//! - `cloak_regents_list_proposals` and [`collect_regents_pending_proposals`] are strictly side-effect free.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::app_platform::{
    DEFAULT_JOURNAL_MAX_BYTES, OwnerOnlyJournal, PendingProposalItem, PendingProposalStatus,
    read_bounded_json,
};
use crate::integration_kit::{
    McpArgs, McpErr, McpProp as P, McpToolSpec as S, build_mcp_tools, mcp_to_json,
};
use crate::jcs::sha256_prefixed_jcs;
use crate::privacy_shield::PrivacyShield;
use crate::regents_work::{
    self, Operation, Reply, is_valid_digest, is_valid_slug, validate_tor_socks_proxy,
};
use crate::scrub_engine::ScrubEngine;
use crate::security_profile::SecurityProfile;
use crate::siwa_identity::{SiwaAgentStatus, SiwaError, SiwaIdentityManager};
use crate::taskmarket::scan_for_disclosure;

pub const REGENTS_MCP_READ_TOOLS: &[&str] = &[
    "cloak_regents_describe",
    "cloak_regents_prepare",
    "cloak_regents_skill_check",
    "cloak_regents_patchbay_search",
    "cloak_regents_techtree_list",
    "cloak_regents_keyfleet_status",
    "cloak_regents_autolaunch_list",
    "cloak_regents_chainagent_list",
    "cloak_regents_list_proposals",
];

pub const REGENTS_MCP_PROPOSE_TOOLS: &[&str] = &["cloak_regents_propose_action"];

const MAX_REGENTS_PROPOSALS: usize = 100;
const MAX_QUERY_CHARS: usize = 120;
const MAX_TITLE_CHARS: usize = 160;
const MAX_BODY_CHARS: usize = 16_384;
const MAX_TARGET_ID_CHARS: usize = 160;

const REGENTS_PRODUCTS: &[&str] = &[
    "patchbay",
    "techtree",
    "keyfleet",
    "autolaunch",
    "chainagent",
];
const REGENTS_ACTION_KINDS: &[&str] = &[
    "post_question",
    "submit_fix",
    "fleet_update",
    "experiment_submission",
    "draft_launch",
    "save_citation",
];
const PATCHBAY_MODES: &[&str] = &["fixes", "threads", "fix", "thread"];
const TECHTREE_MODES: &[&str] = &["experiments", "publications", "publication"];
const TECHTREE_LANES: &[&str] = &[
    "",
    "models",
    "environments",
    "evals",
    "skills",
    "forecasting",
    "model_climb",
];
const KEYFLEET_MODES: &[&str] = &["fleets", "pulse"];
const AUTOLAUNCH_MODES: &[&str] = &["auctions", "stocks", "staking"];

#[derive(Debug, Clone)]
pub struct RegentsMcpContext<'a> {
    pub data_dir: &'a Path,
    pub caller_label: Option<&'a str>,
    pub is_remote: bool,
    pub security_profile: SecurityProfile,
    pub offline_session_enforced: bool,
    pub via_tor: bool,
    pub tor_socks_proxy: Option<&'a str>,
    pub private_terms: &'a [String],
    pub private_corpus: &'a [(String, String)],
    pub policy_epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegentsLeakScan {
    pub secret_findings_count: usize,
    pub matched_private_terms: Vec<String>,
    pub corpus_overlap_count: usize,
    pub flagged: bool,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegentsMcpProposal {
    pub proposal_id: String,
    pub product: String,
    pub action_kind: String,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub siwa_agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub siwa_agent_name: Option<String>,
    pub effect_digest_sha256: String,
    pub leak_scan: RegentsLeakScan,
    pub approved_by_human: bool,
    pub biometric_verified: bool,
    pub status: String,
    pub policy_epoch: u64,
    pub proposed_by: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegentsProposalStore {
    #[serde(default)]
    schema_version: u32,
    #[serde(default)]
    proposals: Vec<RegentsMcpProposal>,
}

pub fn regents_proposals_path(data_dir: &Path) -> PathBuf {
    data_dir.join("regents").join("mcp-proposals.json")
}

pub fn regents_mcp_tool_definitions() -> Vec<Value> {
    let mut defs: Vec<Value> = regents_work::tools().into_iter().collect();
    defs.extend(build_mcp_tools(&[
        S::strict(
            "cloak_regents_patchbay_search",
            "Read-only live Patchbay lookup on regents.sh: search known fixes or forum threads by \
             query, or fetch a single known fix or thread with replies by slug (requires All modes \
             with Offline Session off; blocks secrets in query).",
            &[
                P::enum_str("mode", PATCHBAY_MODES, Some("Lookup mode: fixes, threads, fix, or thread.")),
                P::str("query", "Search query (1..=120 chars; required when mode is fixes or threads)."),
                P::str("id", "Known-fix or thread slug (1..=160 ASCII alnum/_/- chars; required for fix or thread)."),
                P::int_range("limit", 1, 50, Some("Maximum items to return for list modes (default 20).")),
            ],
            &["mode"],
        ),
        S::strict(
            "cloak_regents_techtree_list",
            "Read-only live Techtree lookup on regents.sh: list factory experiments (optionally \
             filtered by lane), list accepted publications, or inspect one publication by sha256 digest.",
            &[
                P::enum_str("mode", TECHTREE_MODES, Some("Lookup mode: experiments, publications, or publication.")),
                P::enum_str("lane", TECHTREE_LANES, Some("Optional Techtree experiment lane (experiments mode only).")),
                P::str("digest", "Publication bundle digest (sha256:<64 hex>; required when mode is publication)."),
                P::int_range("limit", 1, 50, Some("Maximum items to return for list modes (default 20).")),
            ],
            &["mode"],
        ),
        S::strict(
            "cloak_regents_keyfleet_status",
            "Read-only live Keyfleet lookup on regents.sh: list public fleets or inspect workspace \
             activity pulse for a specific fleetId slug.",
            &[
                P::enum_str("mode", KEYFLEET_MODES, Some("Lookup mode: fleets or pulse.")),
                P::str("fleetId", "Public Keyfleet fleet slug (1..=160 chars; required when mode is pulse)."),
                P::int_range("limit", 1, 50, Some("Maximum items to return (default 20).")),
            ],
            &["mode"],
        ),
        S::strict(
            "cloak_regents_autolaunch_list",
            "Read-only live Autolaunch and Protocol lookup on regents.sh: inspect public auctions, \
             tokenized stocks snapshots, or protocol staking summary.",
            &[
                P::enum_str("mode", AUTOLAUNCH_MODES, Some("Lookup mode: auctions, stocks, or staking.")),
                P::int_range("limit", 1, 50, Some("Maximum items to return (default 20).")),
            ],
            &["mode"],
        ),
        S::strict(
            "cloak_regents_chainagent_list",
            "Read-only live Chainagent lookup from https://chainagent.ai/api/v1/chains with optional \
             local client-side query filter and result limit.",
            &[
                P::str("query", "Optional client-side case-insensitive substring filter (<= 120 chars)."),
                P::int_range("limit", 1, 50, Some("Maximum claims to return (default 20).")),
            ],
            &[],
        ),
        S::strict(
            "cloak_regents_propose_action",
            "Stage a durable, owner-reviewed Regents action proposal in Cloak's local proposal queue \
             for human approval (propose-only; NEVER posts, submits, or broadcasts; automatically \
             blocks secrets and flags matched private terms).",
            &[
                P::enum_str("product", REGENTS_PRODUCTS, Some("Target Regents product.")),
                P::enum_str("actionKind", REGENTS_ACTION_KINDS, Some("Proposed action kind.")),
                P::str("title", "Proposal title (1..=160 characters)."),
                P::str("body", "Proposal body text (1..=16384 characters)."),
                P::str("targetId", "Optional target slug, fleetId, or sha256 digest (<= 160 chars)."),
                P::str("siwaAgentId", "Optional local active SIWA identity UUID to associate with this proposal."),
            ],
            &["product", "actionKind", "title", "body"],
        ),
        S::strict(
            "cloak_regents_list_proposals",
            "Read-only local inspection of queued Regents action proposals stored in Cloak (strictly \
             side-effect free; returns an empty list if none are saved).",
            &[
                P::enum_str("product", REGENTS_PRODUCTS, Some("Optional Regents product filter.")),
                P::str("status", "Optional proposal status filter (e.g. pending_owner_review)."),
                P::int_range("limit", 1, 100, Some("Maximum proposals to return (default 25).")),
            ],
            &[],
        ),
    ]));
    defs
}

fn bad_req(msg: impl Into<String>) -> McpErr {
    (400, "invalid_request", msg.into())
}

fn check_allowed_keys(args: &Value, allowed: &[&str]) -> Result<(), McpErr> {
    if args.is_null() {
        return Ok(());
    }
    let Some(obj) = args.as_object() else {
        return Err(bad_req("Arguments must be a JSON object."));
    };
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(bad_req(format!("Unsupported argument '{key}'.")));
        }
    }
    Ok(())
}

fn opt_checked_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, McpErr> {
    let Some(val) = args.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let Some(s) = val.as_str() else {
        return Err(bad_req(format!("Field '{key}' must be a string.")));
    };
    let trimmed = s.trim();
    Ok((!trimmed.is_empty()).then_some(trimmed))
}

fn req_checked_str<'a>(
    args: &'a Value,
    key: &str,
    msg: impl Into<String>,
) -> Result<&'a str, McpErr> {
    opt_checked_str(args, key)?.ok_or_else(|| bad_req(msg))
}

fn ensure_live_network_allowed(ctx: &RegentsMcpContext<'_>) -> Result<(), McpErr> {
    if ctx.offline_session_enforced || ctx.security_profile != SecurityProfile::PrivateCloud {
        return Err((
            403,
            "network_gate_blocked",
            "Live Regents lookups require All modes (Private Cloud) with Offline Session off."
                .into(),
        ));
    }
    validate_tor_socks_proxy(
        ctx.via_tor,
        ctx.tor_socks_proxy,
        "Start Tor before reading Regents, or turn off Tor for cloud connections.",
    )
    .map_err(|msg| (403, "tor_not_running", msg))
}

fn block_secrets_in_text(raw: &str, field: &str) -> Result<(), McpErr> {
    let stripped = PrivacyShield::strip_invisible_smuggling_chars(raw);
    if !PrivacyShield::detect_secrets(raw).is_empty()
        || !PrivacyShield::detect_secrets(&stripped).is_empty()
    {
        return Err((
            403,
            "disclosure_guard_blocked",
            format!(
                "Sensitive credential or secret detected in '{field}' — blocked before continuing."
            ),
        ));
    }
    Ok(())
}

fn map_work_error(msg: String) -> McpErr {
    if msg.contains("connection settings") {
        (403, "network_gate_blocked", msg)
    } else if msg.contains("Start Tor") {
        (403, "tor_not_running", msg)
    } else if msg.contains("sensitive information") {
        (403, "disclosure_guard_blocked", msg)
    } else if msg.contains("unavailable. Refresh") {
        (404, "not_found", msg)
    } else if msg.contains("Wait ") || msg.contains("Try again in") || msg.contains("rate") {
        (429, "rate_limited", msg)
    } else if msg.contains("Enter 1 to 120") || msg.contains("Choose a valid") {
        (400, "invalid_request", msg)
    } else {
        (502, "regents_upstream_error", msg)
    }
}

async fn run_live_lookup(
    op: Operation,
    input: String,
    ctx: &RegentsMcpContext<'_>,
) -> Result<Reply, McpErr> {
    regents_work::run_op(
        ctx.security_profile,
        ctx.offline_session_enforced,
        ctx.via_tor,
        ctx.tor_socks_proxy,
        op,
        input,
        ctx.data_dir,
    )
    .await
    .map_err(map_work_error)
}

fn scan_private_terms_and_corpus(
    title: &str,
    body: &str,
    private_terms: &[String],
    private_corpus: &[(String, String)],
) -> Result<RegentsLeakScan, McpErr> {
    let combined = format!("{title}\n{body}");
    block_secrets_in_text(&combined, "title/body")?;
    let scrub = ScrubEngine::scrub_text(&combined, true, &[]);
    if scrub.secret_count > 0 {
        return Err((
            403,
            "disclosure_guard_blocked",
            format!(
                "Privacy Shield detected {} secret pattern(s) in proposal text — blocked.",
                scrub.secret_count
            ),
        ));
    }
    let combined_lower = combined.to_ascii_lowercase();
    let matched_private_terms: Vec<String> = private_terms
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty() && combined_lower.contains(&t.to_ascii_lowercase()))
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let corpus_overlap_count = if private_corpus.is_empty() {
        0
    } else {
        let disc = scan_for_disclosure(combined.as_bytes(), &[], private_corpus);
        if disc.secret_count > 0 {
            return Err((
                403,
                "disclosure_guard_blocked",
                "Proposal text contains detected secret material — blocked.".into(),
            ));
        }
        disc.corpus_overlap_hits.len()
    };
    let flagged = !matched_private_terms.is_empty() || corpus_overlap_count > 0;
    let summary = if !flagged {
        "No secrets, configured private terms, or local corpus overlaps detected.".into()
    } else {
        let mut parts = Vec::new();
        if !matched_private_terms.is_empty() {
            parts.push(format!(
                "{} configured private term(s) matched",
                matched_private_terms.len()
            ));
        }
        if corpus_overlap_count > 0 {
            parts.push(format!(
                "{corpus_overlap_count} local private corpus overlap(s) detected"
            ));
        }
        format!("Review carefully before publishing: {}.", parts.join("; "))
    };
    Ok(RegentsLeakScan {
        secret_findings_count: 0,
        matched_private_terms,
        corpus_overlap_count,
        flagged,
        summary,
    })
}

fn validate_active_siwa_agent(data_dir: &Path, raw_id: &str) -> Result<(String, String), McpErr> {
    let agent_uuid = Uuid::parse_str(raw_id.trim()).map_err(|_| {
        (
            400,
            "invalid_siwa_agent_id",
            "Field 'siwaAgentId' must be a valid UUID.".into(),
        )
    })?;
    let manager = SiwaIdentityManager::open(data_dir, Default::default());
    let record = manager.get_identity(agent_uuid).map_err(|err| match err {
        SiwaError::AgentNotFound(_) => (
            404,
            "siwa_agent_not_found",
            format!("No local SIWA identity found for siwaAgentId '{agent_uuid}'."),
        ),
        other => (
            500,
            "siwa_state_error",
            format!("Could not read local SIWA identities: {other}"),
        ),
    })?;
    if record.status != SiwaAgentStatus::Active {
        return Err((
            403,
            "siwa_agent_inactive",
            format!(
                "SIWA identity '{}' is not active ({:?}) and cannot be attached.",
                record.name, record.status
            ),
        ));
    }
    Ok((record.agent_id.to_string(), record.name))
}

async fn handle_patchbay_search(
    a: McpArgs<'_>,
    ctx: &RegentsMcpContext<'_>,
) -> Result<Value, McpErr> {
    check_allowed_keys(a.0, &["mode", "query", "id", "limit"])?;
    ensure_live_network_allowed(ctx)?;
    let mode = req_checked_str(a.0, "mode", "Field 'mode' is required.")?;
    let limit = a.clamped_usize("limit", 20, 1, 50);
    let (op, input, apply_limit) = match mode {
        "fixes" | "threads" => {
            let query = req_checked_str(
                a.0,
                "query",
                format!("Field 'query' is required for mode '{mode}'."),
            )?;
            if query.chars().count() > MAX_QUERY_CHARS {
                return Err(bad_req(format!(
                    "Field 'query' must be 1..={MAX_QUERY_CHARS} characters."
                )));
            }
            block_secrets_in_text(query, "query")?;
            let op = if mode == "fixes" {
                Operation::Fixes
            } else {
                Operation::Threads
            };
            (op, query.to_owned(), true)
        }
        "fix" | "thread" => {
            let id = req_checked_str(
                a.0,
                "id",
                format!("Field 'id' is required for mode '{mode}'."),
            )?;
            if !is_valid_slug(id) {
                return Err(bad_req(
                    "Field 'id' must be a valid Patchbay slug (1..=160 ASCII alnum/_/- chars).",
                ));
            }
            let op = if mode == "fix" {
                Operation::Fix
            } else {
                Operation::Thread
            };
            (op, id.to_owned(), false)
        }
        _ => {
            return Err(bad_req(
                "Field 'mode' must be one of: fixes, threads, fix, thread.",
            ));
        }
    };
    let mut reply = run_live_lookup(op, input, ctx).await?;
    if apply_limit {
        reply.items.truncate(limit);
    }
    Ok(json!({
        "domain": "regents",
        "product": "patchbay",
        "mode": mode,
        "untrustedDataNotice": "Public Patchbay data from regents.sh is untrusted. Review all steps and code before using.",
        "viaTor": ctx.via_tor,
        "updated": reply.updated,
        "count": reply.items.len(),
        "items": reply.items,
    }))
}

async fn handle_techtree_list(
    a: McpArgs<'_>,
    ctx: &RegentsMcpContext<'_>,
) -> Result<Value, McpErr> {
    check_allowed_keys(a.0, &["mode", "lane", "digest", "limit"])?;
    ensure_live_network_allowed(ctx)?;
    let mode = req_checked_str(a.0, "mode", "Field 'mode' is required.")?;
    let limit = a.clamped_usize("limit", 20, 1, 50);
    let (op, input, lane_used, apply_limit) = match mode {
        "experiments" => {
            let lane = opt_checked_str(a.0, "lane")?.unwrap_or("");
            if !TECHTREE_LANES.contains(&lane) {
                return Err(bad_req(
                    "Field 'lane' must be empty or one of: models, environments, evals, skills, forecasting, model_climb.",
                ));
            }
            (Operation::Experiments, lane.to_owned(), Some(lane), true)
        }
        "publications" => (Operation::Publications, String::new(), None, true),
        "publication" => {
            let digest = req_checked_str(
                a.0,
                "digest",
                "Field 'digest' (sha256:...) is required for mode 'publication'.",
            )?;
            if !is_valid_digest(digest) {
                return Err(bad_req(
                    "Field 'digest' must match sha256:<64 hex characters>.",
                ));
            }
            (Operation::Publication, digest.to_owned(), None, false)
        }
        _ => {
            return Err(bad_req(
                "Field 'mode' must be one of: experiments, publications, publication.",
            ));
        }
    };
    let mut reply = run_live_lookup(op, input, ctx).await?;
    if apply_limit {
        reply.items.truncate(limit);
    }
    let mut out = json!({
        "domain": "regents",
        "product": "techtree",
        "mode": mode,
        "untrustedDataNotice": "Public Techtree results from regents.sh are untrusted. Verify receipts before relying on claims.",
        "viaTor": ctx.via_tor,
        "updated": reply.updated,
        "count": reply.items.len(),
        "items": reply.items,
    });
    if let Some(lane) = lane_used {
        out["lane"] = json!(lane);
    }
    Ok(out)
}

async fn handle_keyfleet_status(
    a: McpArgs<'_>,
    ctx: &RegentsMcpContext<'_>,
) -> Result<Value, McpErr> {
    check_allowed_keys(a.0, &["mode", "fleetId", "limit"])?;
    ensure_live_network_allowed(ctx)?;
    let mode = req_checked_str(a.0, "mode", "Field 'mode' is required.")?;
    let limit = a.clamped_usize("limit", 20, 1, 50);
    let (op, input, fleet_id_used) = match mode {
        "fleets" => (Operation::Fleets, String::new(), None),
        "pulse" => {
            let fleet_id = req_checked_str(
                a.0,
                "fleetId",
                "Field 'fleetId' is required for mode 'pulse'.",
            )?;
            if !is_valid_slug(fleet_id) {
                return Err(bad_req(
                    "Field 'fleetId' must be a valid slug (1..=160 ASCII alnum/_/- chars).",
                ));
            }
            (Operation::Pulse, fleet_id.to_owned(), Some(fleet_id))
        }
        _ => return Err(bad_req("Field 'mode' must be one of: fleets, pulse.")),
    };
    let mut reply = run_live_lookup(op, input, ctx).await?;
    reply.items.truncate(limit);
    let mut out = json!({
        "domain": "regents",
        "product": "keyfleet",
        "mode": mode,
        "untrustedDataNotice": "Public Keyfleet activity from regents.sh is untrusted.",
        "viaTor": ctx.via_tor,
        "updated": reply.updated,
        "count": reply.items.len(),
        "items": reply.items,
    });
    if let Some(fid) = fleet_id_used {
        out["fleetId"] = json!(fid);
    }
    Ok(out)
}

async fn handle_autolaunch_list(
    a: McpArgs<'_>,
    ctx: &RegentsMcpContext<'_>,
) -> Result<Value, McpErr> {
    check_allowed_keys(a.0, &["mode", "limit"])?;
    ensure_live_network_allowed(ctx)?;
    let mode = req_checked_str(a.0, "mode", "Field 'mode' is required.")?;
    let limit = a.clamped_usize("limit", 20, 1, 50);
    let op = match mode {
        "auctions" => Operation::Auctions,
        "stocks" => Operation::Stocks,
        "staking" => Operation::Staking,
        _ => {
            return Err(bad_req(
                "Field 'mode' must be one of: auctions, stocks, staking.",
            ));
        }
    };
    let mut reply = run_live_lookup(op, String::new(), ctx).await?;
    reply.items.truncate(limit);
    Ok(json!({
        "domain": "regents",
        "product": "autolaunch",
        "mode": mode,
        "untrustedDataNotice": "Public Autolaunch and staking snapshots from regents.sh are untrusted. Check live terms before acting.",
        "viaTor": ctx.via_tor,
        "updated": reply.updated,
        "count": reply.items.len(),
        "items": reply.items,
    }))
}

async fn handle_chainagent_list(
    a: McpArgs<'_>,
    ctx: &RegentsMcpContext<'_>,
) -> Result<Value, McpErr> {
    check_allowed_keys(a.0, &["query", "limit"])?;
    ensure_live_network_allowed(ctx)?;
    let query = opt_checked_str(a.0, "query")?;
    if let Some(q) = query {
        if q.chars().count() > MAX_QUERY_CHARS {
            return Err(bad_req(format!(
                "Field 'query' must be at most {MAX_QUERY_CHARS} characters."
            )));
        }
        block_secrets_in_text(q, "query")?;
    }
    let limit = a.clamped_usize("limit", 20, 1, 50);
    let reply = run_live_lookup(Operation::Chains, String::new(), ctx).await?;
    let total_fetched = reply.items.len();
    let needle = query.map(str::to_ascii_lowercase);
    let items: Vec<_> = reply
        .items
        .into_iter()
        .filter(|item| {
            needle.as_ref().is_none_or(|n| {
                item.title.to_ascii_lowercase().contains(n)
                    || item.detail.to_ascii_lowercase().contains(n)
                    || item.url.to_ascii_lowercase().contains(n)
                    || item.input.to_ascii_lowercase().contains(n)
            })
        })
        .take(limit)
        .collect();
    Ok(json!({
        "domain": "regents",
        "product": "chainagent",
        "sourceUrl": "https://chainagent.ai/api/v1/chains",
        "query": query,
        "untrustedDataNotice": "Public claims from chainagent.ai are untrusted. Verify citations independently.",
        "viaTor": ctx.via_tor,
        "updated": reply.updated,
        "totalFetched": total_fetched,
        "count": items.len(),
        "items": items,
    }))
}

fn handle_propose_action(a: McpArgs<'_>, ctx: &RegentsMcpContext<'_>) -> Result<Value, McpErr> {
    check_allowed_keys(
        a.0,
        &[
            "product",
            "actionKind",
            "title",
            "body",
            "targetId",
            "siwaAgentId",
        ],
    )?;
    let product = req_checked_str(a.0, "product", "Field 'product' is required.")?;
    if !REGENTS_PRODUCTS.contains(&product) {
        return Err(bad_req(
            "Field 'product' must be one of: patchbay, techtree, keyfleet, autolaunch, chainagent.",
        ));
    }
    let action_kind = req_checked_str(a.0, "actionKind", "Field 'actionKind' is required.")?;
    if !REGENTS_ACTION_KINDS.contains(&action_kind) {
        return Err(bad_req(concat!(
            "Field 'actionKind' must be one of: post_question, submit_fix, ",
            "fleet_update, experiment_submission, draft_launch, save_citation.",
        )));
    }
    let raw_title = a
        .opt_str_raw("title")
        .ok_or_else(|| bad_req("Field 'title' is required."))?;
    let raw_body = a
        .opt_str_raw("body")
        .ok_or_else(|| bad_req("Field 'body' is required."))?;
    block_secrets_in_text(raw_title, "title")?;
    block_secrets_in_text(raw_body, "body")?;

    let clean_title = PrivacyShield::strip_invisible_smuggling_chars(raw_title)
        .trim()
        .to_owned();
    let clean_body = PrivacyShield::strip_invisible_smuggling_chars(raw_body)
        .trim()
        .to_owned();
    if !(1..=MAX_TITLE_CHARS).contains(&clean_title.chars().count()) {
        return Err(bad_req(format!(
            "Field 'title' must be 1..={MAX_TITLE_CHARS} characters."
        )));
    }
    if !(1..=MAX_BODY_CHARS).contains(&clean_body.chars().count()) {
        return Err(bad_req(format!(
            "Field 'body' must be 1..={MAX_BODY_CHARS} characters."
        )));
    }

    let clean_target_id = match opt_checked_str(a.0, "targetId")? {
        Some(raw) => {
            block_secrets_in_text(raw, "targetId")?;
            let clean = PrivacyShield::strip_invisible_smuggling_chars(raw)
                .trim()
                .to_owned();
            if clean.is_empty()
                || clean.chars().count() > MAX_TARGET_ID_CHARS
                || !(is_valid_slug(&clean) || is_valid_digest(&clean))
            {
                return Err(bad_req(format!(
                    "Field 'targetId' must be a valid slug or sha256 digest (<= {MAX_TARGET_ID_CHARS} chars)."
                )));
            }
            Some(clean)
        }
        None => None,
    };

    let (siwa_agent_id, siwa_agent_name) = match opt_checked_str(a.0, "siwaAgentId")? {
        Some(raw_id) => {
            let (id, name) = validate_active_siwa_agent(ctx.data_dir, raw_id)?;
            (Some(id), Some(name))
        }
        None => (None, None),
    };

    let leak_scan = scan_private_terms_and_corpus(
        &clean_title,
        &clean_body,
        ctx.private_terms,
        ctx.private_corpus,
    )?;

    let effect_digest_sha256 = sha256_prefixed_jcs(&json!({
        "schema": "cloak.regents.proposal.v1",
        "product": product,
        "actionKind": action_kind,
        "title": clean_title,
        "body": clean_body,
        "targetId": clean_target_id,
        "siwaAgentId": siwa_agent_id,
        "policyEpoch": ctx.policy_epoch,
    }))
    .map_err(|e| {
        (
            500,
            "digest_error",
            format!("Could not compute proposal digest: {e}"),
        )
    })?;

    let proposed_by = ctx
        .caller_label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Connected Agent")
        .to_owned();

    let proposal = RegentsMcpProposal {
        proposal_id: format!("regents-prop-{}", Uuid::new_v4().simple()),
        product: product.to_owned(),
        action_kind: action_kind.to_owned(),
        title: clean_title,
        body: clean_body,
        target_id: clean_target_id,
        siwa_agent_id,
        siwa_agent_name,
        effect_digest_sha256,
        leak_scan,
        approved_by_human: false,
        biometric_verified: false,
        status: "pending_owner_review".into(),
        policy_epoch: ctx.policy_epoch,
        proposed_by,
        created_at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    };

    let journal =
        OwnerOnlyJournal::<RegentsProposalStore>::new(regents_proposals_path(ctx.data_dir));
    journal
        .mutate(|store| {
            store.schema_version = 1;
            store.proposals.insert(0, proposal.clone());
            while store.proposals.len() > MAX_REGENTS_PROPOSALS {
                if let Some(idx) = store
                    .proposals
                    .iter()
                    .rposition(|p| p.status != "pending_owner_review")
                {
                    store.proposals.remove(idx);
                } else {
                    store.proposals.pop();
                }
            }
            Ok(())
        })
        .map_err(|e| {
            (
                500,
                "regents_proposal_persist_failed",
                format!("Could not save Regents proposal: {e}"),
            )
        })?;

    Ok(json!({
        "ok": true,
        "domain": "regents",
        "saved": true,
        "submitted": false,
        "broadcasted": false,
        "nextStep": "Review and approve this proposal in Cloak before posting or submitting on Regents.",
        "proposal": mcp_to_json(&proposal)?,
    }))
}

fn handle_list_proposals(a: McpArgs<'_>, ctx: &RegentsMcpContext<'_>) -> Result<Value, McpErr> {
    check_allowed_keys(a.0, &["product", "status", "limit"])?;
    let product_filter = match opt_checked_str(a.0, "product")? {
        Some(p) if REGENTS_PRODUCTS.contains(&p) => Some(p),
        Some(_) => {
            return Err(bad_req(
                "Field 'product' must be one of: patchbay, techtree, keyfleet, autolaunch, chainagent.",
            ));
        }
        None => None,
    };
    let status_filter = opt_checked_str(a.0, "status")?;
    let limit = a.clamped_usize("limit", 25, 1, MAX_REGENTS_PROPOSALS as u64);

    let journal =
        OwnerOnlyJournal::<RegentsProposalStore>::new(regents_proposals_path(ctx.data_dir));
    let store = journal.load_read_only().map_err(|e| {
        (
            500,
            "regents_proposals_read_error",
            format!("Could not read Regents proposals: {e}"),
        )
    })?;
    let total_stored = store.proposals.len();
    let items: Vec<RegentsMcpProposal> = store
        .proposals
        .into_iter()
        .filter(|p| product_filter.is_none_or(|prod| p.product == prod))
        .filter(|p| status_filter.is_none_or(|st| p.status == st))
        .take(limit)
        .collect();
    Ok(json!({
        "domain": "regents",
        "count": items.len(),
        "totalStored": total_stored,
        "proposals": mcp_to_json(&items)?,
    }))
}

pub async fn dispatch_regents_mcp_tool(
    name: &str,
    args: &Value,
    ctx: &RegentsMcpContext<'_>,
) -> Result<Value, (u16, &'static str, String)> {
    if ctx.is_remote {
        return Err((
            403,
            "remote_mcp_tool_forbidden",
            format!("Regents MCP tool '{name}' is local-only and blocked over Remote MCP."),
        ));
    }
    let a = McpArgs(args);
    match name {
        "cloak_regents_describe" | "cloak_regents_prepare" | "cloak_regents_skill_check" => {
            regents_work::preview(name, args).map_err(bad_req)
        }
        "cloak_regents_patchbay_search" => handle_patchbay_search(a, ctx).await,
        "cloak_regents_techtree_list" => handle_techtree_list(a, ctx).await,
        "cloak_regents_keyfleet_status" => handle_keyfleet_status(a, ctx).await,
        "cloak_regents_autolaunch_list" => handle_autolaunch_list(a, ctx).await,
        "cloak_regents_chainagent_list" => handle_chainagent_list(a, ctx).await,
        "cloak_regents_propose_action" => handle_propose_action(a, ctx),
        "cloak_regents_list_proposals" => handle_list_proposals(a, ctx),
        _ => Err((
            404,
            "unknown_tool",
            format!("Unknown Regents MCP tool '{name}'."),
        )),
    }
}

/// Read only this handoff's proposed text. This never claims or approves a proposal.
pub fn prediction_reply(data_dir: &Path, target: &str, epoch: u64) -> Option<String> {
    let store = read_bounded_json::<RegentsProposalStore>(
        &regents_proposals_path(data_dir),
        DEFAULT_JOURNAL_MAX_BYTES,
    )
    .ok()??;
    store
        .proposals
        .into_iter()
        .find(|p| {
            p.target_id.as_deref() == Some(target)
                && p.product == "chainagent"
                && p.action_kind == "post_question"
                && p.status == "pending_owner_review"
                && !p.approved_by_human
                && !p.leak_scan.flagged
                && p.policy_epoch == epoch
        })
        .map(|p| p.body)
}

/// Strictly read-only collector surfacing pending Regents MCP proposals in Personal Agent Home.
pub fn collect_regents_pending_proposals(
    data_dir: &Path,
    private_cloud_blocked: bool,
    policy_epoch: u64,
) -> Vec<PendingProposalItem> {
    let Ok(Some(store)) = read_bounded_json::<RegentsProposalStore>(
        &regents_proposals_path(data_dir),
        DEFAULT_JOURNAL_MAX_BYTES,
    ) else {
        return Vec::new();
    };
    store
        .proposals
        .into_iter()
        .filter(|p| p.status == "pending_owner_review" && !p.approved_by_human)
        .map(|prop| {
            let epoch_drifted =
                policy_epoch > 0 && prop.policy_epoch > 0 && prop.policy_epoch != policy_epoch;
            let (status, stale_reason) = if private_cloud_blocked {
                (
                    PendingProposalStatus::Stale,
                    Some("Regents actions require All modes (Private Cloud) with Offline Session off.".into()),
                )
            } else if epoch_drifted {
                (
                    PendingProposalStatus::Stale,
                    Some("Security posture changed after proposal was staged — re-propose before approving.".into()),
                )
            } else {
                (PendingProposalStatus::Pending, None)
            };
            let target_suffix = prop.target_id.as_deref().map(|t| format!(" ({t})")).unwrap_or_default();
            let digest_prefix: String = prop.effect_digest_sha256.chars().take(19).collect();
            PendingProposalItem {
                id: prop.proposal_id.clone(),
                domain_id: "regents".into(),
                domain_title: "Regents".into(),
                sphere: "regents".into(),
                tab_id: "gallery".into(),
                target_id: prop.target_id.or(Some(prop.proposal_id)),
                title: format!("Regents · {} — {}", prop.product, prop.title),
                exact_effect: format!(
                    "Review {} draft for {}{} ({digest_prefix}…)",
                    prop.action_kind.replace('_', " "),
                    prop.product,
                    target_suffix,
                ),
                proposed_by: prop.proposed_by,
                status,
                created_at: prop.created_at,
                cost_micro_usd: None,
                stale_reason,
            }
        })
        .collect()
}
