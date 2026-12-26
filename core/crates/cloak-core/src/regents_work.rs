//! Regents. Public lookups and local reads are separate from owner pairing.
use crate::{
    DEFAULT_REGENTS_SERVICE_URL as SITE, DEFAULT_SIWA_AUDIENCE, PrivacyShield, SecurityProfile,
    SiwaActionGrant, SiwaAgentRecord, SiwaAgentStatus, SiwaError, SiwaIdentityManager,
    taskmarket_tempo::TorSocksResolver,
    work_http::{self, BoundedReadError, InFlightRegistry},
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::Path, sync::LazyLock, time::Duration};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    op: Operation,
    input: String,
    #[serde(default, alias = "request_id")]
    request_id: Option<String>,
}

impl Request {
    pub fn cancel_if_cancel(&self) -> Option<Reply> {
        if self.op != Operation::Cancel { return None; }
        let target = self.request_id.as_deref().and_then(InFlightRegistry::valid_key).unwrap_or(&self.input);
        cancel_request(target);
        Some(reply(vec![]))
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Operation {
    Catalog, Cancel, Identities, Defend, Fixes, Fix, Threads, Thread, Experiments,
    Publications, Publication, Fleets, Pulse, Auctions, Stocks, Chains, Staking,
}

#[derive(Serialize)]
pub struct Reply {
    pub(crate) items: Vec<Item>,
    pub(crate) updated: String,
}

#[derive(Default, Serialize)]
pub(crate) struct Item {
    pub(crate) kind: &'static str,
    pub(crate) title: String,
    pub(crate) detail: String,
    pub(crate) url: String,
    pub(crate) op: &'static str,
    pub(crate) input: String,
}

fn reply(items: Vec<Item>) -> Reply {
    Reply { items, updated: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true) }
}

const PRODUCTS: &[(&str, &str, &str, &str, &str)] = &[
    ("techtree", "Techtree", "Compare experiments and check published results.", "experiments", "https://regents.sh/techtree/results"),
    ("keyfleet", "Keyfleet", "Explore public fleet activity and draft an update.", "fleets", "https://regents.sh/keyfleet/app"),
    ("patchbay", "Patchbay", "Find a fix or draft a question.", "fixes", "https://regents.sh/patchbay/app"),
    ("autolaunch", "Autolaunch", "Inspect a market snapshot. Check current terms on the web.", "auctions", "https://regents.sh/autolaunch/auctions"),
    ("chainagent", "Chainagent", "Read public claims and save a citation from chainagent.ai.", "chains", "https://chainagent.ai/"),
    ("siwa", "SIWA", "Review identities and permissions recorded on this device.", "identities", "https://regents.sh/account/agents"),
    ("protocol", "Protocol", "Check public staking totals and rewards.", "staking", "https://regents.sh/stake"),
    ("mobile", "Mobile", "Check your phone connection and companion setup.", "", "https://regents.sh/mobile"),
    ("cloak", "Cloak", "Check your connection settings and local model.", "", "https://regents.sh/cloak"),
    ("defend", "Defend", "Read a repair record on this device without running a check.", "defend", "https://regents.sh/docs/cli"),
];

fn catalog() -> Vec<Item> {
    PRODUCTS.iter().map(|&(kind, title, detail, op, url)| Item { kind, title: title.into(), detail: detail.into(), url: url.into(), op, input: String::new() }).collect()
}

// Local agents can describe the controls and return a preview to their caller.
// Neither operation has a handle to desktop state, the network or the file system.
const DRAFT_PRODUCTS: [&str; 5] = ["patchbay", "techtree", "keyfleet", "autolaunch", "chainagent"];

pub(crate) fn tools() -> [Value; 3] {
    [
        json!({"name": "cloak_regents_describe", "description": "List Regents products, public destinations and desktop controls. No current selection or account data.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}}),
        json!({"name": "cloak_regents_prepare", "description": "Prepare text to present for review using only the fields you supply. Does not save, send, or post it.",
            "inputSchema": {"type": "object", "additionalProperties": false, "required": ["product","title"],
                "properties": {"product": {"type":"string","enum": DRAFT_PRODUCTS}, "title": {"type":"string","minLength":1,"maxLength":160}, "body": {"type":"string","maxLength":16384}}}}),
        json!({
            "name": "cloak_regents_skill_check",
            "description": concat!(
                "Check a proposed SKILL.md edit against your current SKILL.md locally at $0. ",
                "Scans for secrets, computes diff and case balance, and prepares the 1-call Techtree check."
            ),
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["currentSkillMd", "proposedSkillMd"],
                "properties": {
                    "currentSkillMd": {"type": "string", "minLength": 1, "maxLength": 65536},
                    "proposedSkillMd": {"type": "string", "minLength": 1, "maxLength": 65536},
                    "targetModel": {"type": "string", "maxLength": 120},
                    "targetEffort": {
                        "type": "string",
                        "enum": ["none", "default", "low", "medium", "high", "xhigh", "persistent"]
                    },
                    "targetTiers": {
                        "type": "array",
                        "items": {"type": "string", "enum": ["frontier", "mid_level", "small_model"]}
                    },
                    "targetHarness": {"type": "string", "maxLength": 64},
                    "depth": {"type": "string", "enum": ["quick", "standard", "deep"]},
                    "cases": {"type": "array", "items": {"type": "object"}}
                }
            }
        }),
    ]
}

pub(crate) fn preview(name: &str, args: &Value) -> Result<Value, String> {
    if name == "cloak_regents_describe" {
        if !args.is_null() && args != &json!({}) { return Err("This tool takes no arguments.".into()); }
        return Ok(json!({"products": catalog(), "tab": "cloak.rail.regents", "productControl": "cloak.regents.product.<kind>", "actionControl": "cloak.regents.action.<op>"}));
    }
    if name == "cloak_regents_skill_check" {
        return preview_skill_check(args);
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Draft { product: String, title: String, body: Option<String> }
    let Draft { product, title, body } = serde_json::from_value(args.clone()).map_err(|_| "Supply a product, title and optional body.")?;
    let body = body.unwrap_or_else(|| if product == "patchbay" { "What I expected\n\nWhat happened\n\nWhat I tried\n".into() } else { String::new() });
    if !DRAFT_PRODUCTS.contains(&product.as_str()) || title.trim().is_empty() || title.chars().count() > 160 || body.chars().count() > 16_384 {
        return Err("Choose a supported product and check the title and body lengths.".into());
    }
    Ok(json!({"product": product, "title": title, "body": body, "state": "preview", "saved": false, "submitted": false}))
}

pub(crate) fn is_valid_slug(s: &str) -> bool {
    slug(s)
}

pub(crate) fn is_valid_digest(s: &str) -> bool {
    digest(s)
}

fn skill_tier_info(model: &str) -> (&'static str, u32) {
    let m = model.to_ascii_lowercase();
    if ["nemotron", "qwen3-4b", "inkling", "mini", "nano", "4b", "8b", "9b", "small"].iter().any(|k| m.contains(k)) {
        ("small_model", 100)
    } else if ["qwen4", "qwen3-14b", "qwen3.5", "gemma", "sonnet", "flash", "14b", "27b", "35b"].iter().any(|k| m.contains(k)) {
        ("mid_level", 200)
    } else {
        ("frontier", 500)
    }
}

fn preview_skill_check(args: &Value) -> Result<Value, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct SkillCheckArgs {
        current_skill_md: String,
        proposed_skill_md: String,
        target_model: Option<String>,
        target_effort: Option<String>,
        target_tiers: Option<Vec<String>>,
        target_harness: Option<String>,
        depth: Option<String>,
        cases: Option<Vec<Value>>,
    }
    let req: SkillCheckArgs = serde_json::from_value(args.clone()).map_err(|_| {
        "Supply currentSkillMd and proposedSkillMd (optional targetModel, targetEffort, targetTiers, targetHarness, depth, cases)."
    })?;
    let (curr, prop) = (req.current_skill_md.trim(), req.proposed_skill_md.trim());
    if curr.is_empty() || prop.is_empty() || req.current_skill_md.len() > 65_536 || req.proposed_skill_md.len() > 65_536 {
        return Err("Both currentSkillMd and proposedSkillMd must be non-empty and <= 64 KiB.".into());
    }
    let mut secret_kinds: Vec<String> = PrivacyShield::detect_secrets(&req.current_skill_md)
        .into_iter().chain(PrivacyShield::detect_secrets(&req.proposed_skill_md)).map(|f| f.kind).collect();
    secret_kinds.sort();
    secret_kinds.dedup();
    let blocked_by_secrets = !secret_kinds.is_empty();
    fn non_empty(s: &str) -> Vec<&str> { s.lines().map(str::trim).filter(|l| !l.is_empty()).collect() }
    let (curr_lines, prop_lines) = (non_empty(&req.current_skill_md), non_empty(&req.proposed_skill_md));
    let added_lines = prop_lines.iter().filter(|l| !curr_lines.contains(l)).count();
    let removed_lines = curr_lines.iter().filter(|l| !prop_lines.contains(l)).count();
    let identical = curr == prop;
    let (curr_words, prop_words) = (curr.split_whitespace().count(), prop.split_whitespace().count());
    let prop_tokens_est = prop.len().div_ceil(4);
    let cases = req.cases.unwrap_or_default();
    let count_kind = |k| cases.iter().filter(|c| c.get("kind").and_then(Value::as_str) == Some(k)).count();
    fn opt<'a>(v: &'a Option<String>, d: &'a str) -> &'a str { v.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(d) }
    let depth = match req.depth.as_deref() { Some("standard") => "standard", Some("deep") => "deep", _ => "quick" };
    let (target_model, target_effort, target_harness) =
        (opt(&req.target_model, "gemini-4-neon"), opt(&req.target_effort, "high"), opt(&req.target_harness, "cloak"));
    let (model_tier, base_cents) = skill_tier_info(target_model);
    let mut target_tiers: Vec<String> = req.target_tiers.unwrap_or_default().into_iter()
        .filter(|t| matches!(t.as_str(), "frontier" | "mid_level" | "small_model")).collect();
    target_tiers.sort();
    target_tiers.dedup();
    let slug_name = prop.strip_prefix("---").and_then(|s| s.split("---").next())
        .and_then(|fm| fm.lines().find_map(|l| l.trim().strip_prefix("name:")))
        .map(|s| s.trim().trim_matches(|c| c == '"' || c == '\'')).filter(|s| !s.is_empty()).unwrap_or("skill");
    let tier_row = |t: &str| match t {
        "small_model" => (100u32, "Nemotron_3_Nano_4B_low"),
        "mid_level" => (200, "Qwen4_35B_medium"),
        _ => (500, "Astra_6_3_high"),
    };
    let (cents, variants) = if target_tiers.is_empty() {
        (base_cents, vec![format!("{slug_name}_{}_{target_effort}", target_model.replace(['-', '.', ':'], "_"))])
    } else {
        let cents = target_tiers.iter().map(|t| tier_row(t).0).sum();
        let vs = target_tiers.iter().map(|t| format!("{slug_name}_{}", tier_row(t).1)).collect();
        (cents, vs)
    };
    let price_usdc = format!("{}.{:02}", cents / 100, cents % 100);
    let ready = !blocked_by_secrets && !identical;
    let (headline, next_step) = if blocked_by_secrets {
        (format!("Blocked locally at $0: detected {} before anything left this machine.", secret_kinds.join(", ")),
            "Remove the detected secret(s) and re-run cloak_regents_skill_check.".into())
    } else if identical {
        ("Current and proposed Skill are identical — no edit to verify yet.".into(),
            "Edit proposedSkillMd first, then re-run cloak_regents_skill_check.".into())
    } else {
        (format!("Ready for ${price_usdc} check on {target_model} ({model_tier} · {target_effort}): +{added_lines}/-{removed_lines}."),
            format!("Call techtree_check_skill (dry_run: false) or run `regents techtree skills check` (${price_usdc})."))
    };
    let ep = "https://regents.sh/api/v1/techtree/skills/check";
    Ok(json!({
        "state": "preview", "saved": false, "submitted": false, "costUsd": 0.0,
        "ready": ready, "blockedBySecrets": blocked_by_secrets, "secretKinds": secret_kinds,
        "headline": headline, "nextStep": next_step, "depth": depth, "priceUsdc": price_usdc,
        "targetModel": target_model, "modelTier": model_tier, "targetEffort": target_effort,
        "targetTiers": target_tiers, "targetHarness": target_harness, "deliverableVariants": variants,
        "overTokenBudget": prop_tokens_est > 3_000, "proposedTokensEst": prop_tokens_est,
        "diff": { "identical": identical, "currentWords": curr_words, "proposedWords": prop_words,
            "wordDelta": prop_words as isize - curr_words as isize, "addedLines": added_lines, "removedLines": removed_lines },
        "cases": { "total": cases.len(), "intervene": count_kind("intervene"), "backOff": count_kind("back_off") },
        "forAgents": {
            "readyToRun": ready, "blockedBySecrets": blocked_by_secrets, "modelTier": model_tier,
            "targetModel": target_model, "targetEffort": target_effort, "targetTiers": target_tiers,
            "deliverableVariants": variants, "mcpTool": "techtree_check_skill",
            "cliCommand": "regents techtree skills check --stdin", "httpEndpoint": ep,
            "stripeMppCmd": format!("npx @stripe/link-cli mpp pay {ep} -X POST -d @request.json"),
            "tempoMppCmd": format!("tempo request -X POST {ep} --json @request.json"),
            "baseX402Cmd": format!("purl -X POST {ep} -d @request.json")
        }
    }))
}

fn slug(s: &str) -> bool { (1..=160).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')) }
fn digest(s: &str) -> bool { s.strip_prefix("sha256:").is_some_and(|d| d.len() == 64 && d.bytes().all(|c| c.is_ascii_hexdigit())) }

/// External browser handoffs only. The sole query selects a public experiment.
pub fn valid_url(url: &str) -> bool {
    if url.is_empty() { return false; }
    if PRODUCTS.iter().any(|p| p.4 == url) { return true; }
    if let Some(id) = url.strip_prefix("https://chainagent.ai/chains/") { return slug(id); }
    let Some(path) = url.strip_prefix("https://regents.sh/") else { return false; };
    if let Some(selection) = path.strip_prefix("techtree/results?open=") {
        return selection.split_once("#experiment-").is_some_and(|(id, anchor)| slug(id) && id == anchor);
    }
    match path.split('/').collect::<Vec<_>>().as_slice() {
        ["patchbay", "known-fixes" | "posts", id] | ["autolaunch", "stocks", id] => slug(id),
        ["techtree", "results", id] => digest(id),
        ["autolaunch", "auctions", symbol, tail] => slug(symbol) && slug(tail),
        ["keyfleet", "classic" | "trading" | "syndicate" | "cascade" | "accelerant", n] => {
            !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<u64>().is_ok()
        }
        ["keyfleet", "app", "fleets", id] => slug(id),
        _ => false,
    }
}

static IN_FLIGHT: LazyLock<InFlightRegistry> = LazyLock::new(InFlightRegistry::new);

pub(crate) fn validate_tor_socks_proxy(via_tor: bool, tor_socks_proxy: Option<&str>, msg: &str) -> Result<(), String> {
    if !via_tor {
        return Ok(());
    }
    let Some(raw) = tor_socks_proxy.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(msg.to_owned());
    };
    if let Some(path) = raw.strip_prefix("unix:").or_else(|| raw.starts_with('/').then_some(raw)) {
        if path.trim().is_empty() || path.contains("..") {
            return Err(msg.to_owned());
        }
        return Ok(());
    }
    let Ok(url) = reqwest::Url::parse(raw) else {
        return Err(msg.to_owned());
    };
    let scheme_ok = matches!(url.scheme(), "socks5h" | "socks5");
    let host_ok = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "::1" | "[::1]"));
    if !scheme_ok || !host_ok || url.query().is_some() || url.fragment().is_some() {
        return Err(msg.to_owned());
    }
    Ok(())
}

pub fn cancel_request(id: &str) { IN_FLIGHT.cancel(id); }

pub(crate) async fn run_op(
    profile: SecurityProfile,
    offline: bool,
    via_tor: bool,
    tor_socks_proxy: Option<&str>,
    op: Operation,
    input: String,
    data_dir: &Path,
) -> Result<Reply, String> {
    run(
        profile,
        offline,
        via_tor,
        tor_socks_proxy,
        Request {
            op,
            input,
            request_id: None,
        },
        data_dir,
    )
    .await
}

pub async fn run(profile: SecurityProfile, offline: bool, via_tor: bool, tor_socks_proxy: Option<&str>, request: Request, data_dir: &Path) -> Result<Reply, String> {
    if let Some(done) = request.cancel_if_cancel() { return Ok(done); }
    use Operation::*;
    let Request { op, input, request_id } = request;
    let items = match op {
        Catalog => catalog(),
        Cancel => vec![],
        Defend => vec![repair_record(&input)?],
        Identities => identities(data_dir)?,
        _ => {
            if offline || profile != SecurityProfile::PrivateCloud { return Err("Your current connection settings don’t allow public lookups.".into()); }
            let (mut rx, _guard) = IN_FLIGHT.register(request_id.as_deref(), "Lookup canceled.", "Request already in progress.")?;
            tokio::select! { biased; _ = &mut rx => return Err("Lookup canceled.".into()), result = fetch(op, input.trim(), via_tor, tor_socks_proxy) => result? }
        }
    };
    Ok(reply(items))
}

fn identities(dir: &Path) -> Result<Vec<Item>, String> {
    let manager = SiwaIdentityManager::open(dir, Default::default());
    let agents = manager.list_identities().map_err(|_| "Couldn’t read local identities.")?;
    let grants = manager.list_grants(None).map_err(|_| "Couldn’t read local permissions.")?;
    Ok(agents.iter().map(|a| identity(a, &grants)).collect())
}

fn identity(agent: &SiwaAgentRecord, grants: &[SiwaActionGrant]) -> Item {
    let recorded = agent.pairings.iter().any(|p| p.audience == DEFAULT_SIWA_AUDIENCE && p.service_origin == SITE);
    let (kind, op) = match agent.status {
        SiwaAgentStatus::Paused => ("Paused", ""),
        SiwaAgentStatus::Revoked => ("Revoked", ""),
        SiwaAgentStatus::Active if recorded => ("Pairing recorded", "status"),
        SiwaAgentStatus::Active => ("On this device", "pair"),
    };
    let addr = &agent.address;
    let mut detail = format!("{}…{}", addr.get(..6).unwrap_or(""), addr.get(38..).unwrap_or(""));
    if agent.status == SiwaAgentStatus::Active { detail.push_str(" · Active"); }
    for grant in grants.iter().filter(|g| g.agent_id == agent.agent_id && g.is_active(Utc::now())) {
        let actions = grant.allowed_actions.iter().map(|a| a.as_str().trim_start_matches("regents_").replace('_', " ")).collect::<Vec<_>>();
        detail.push_str(&format!("\n{} · {} · {} calls left", grant.service_audience, actions.join(", "), grant.max_calls.saturating_sub(grant.used_calls)));
    }
    Item { kind, op, input: agent.agent_id.to_string(), title: agent.name.clone(), detail, ..Item::default() }
}

/// Main-window actions only. Pairing codes never enter product lookups, drafts or agent tools.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum AgentRequest { Create { input: String }, Pair { input: uuid::Uuid, code: String }, Status { input: uuid::Uuid } }

pub async fn agent(profile: SecurityProfile, offline: bool, via_tor: bool, tor_socks_proxy: Option<&str>, request: AgentRequest, dir: &Path) -> Result<Reply, String> {
    let manager = SiwaIdentityManager::open(dir, Default::default()).with_tor(via_tor, tor_socks_proxy.map(ToOwned::to_owned));
    let (record, result) = match request {
        AgentRequest::Create { input } => {
            let name = input.trim();
            if name.is_empty() || name.chars().count() > 80 { return Err("Enter a name with 1 to 80 characters.".into()); }
            (manager.create_identity(name, None).map_err(|_| "Couldn’t create a local agent. Check device storage.")?, "Created")
        }
        _ if offline || profile != SecurityProfile::PrivateCloud => return Err("Your connection settings don’t allow pairing or status checks.".into()),
        AgentRequest::Pair { input, code } => (manager.pair_with_regents(input, &code, profile).await.map_err(pairing_error)?, "Paired"),
        AgentRequest::Status { input } => manager.regents_status(input, profile).await.map_err(pairing_error)?,
    };
    let grants = manager.list_grants(Some(record.agent_id)).map_err(|_| "Couldn’t read local permissions. Reopen Agents.")?;
    let mut item = identity(&record, &grants);
    item.kind = result;
    Ok(reply(vec![item]))
}

fn pairing_error(error: SiwaError) -> String {
    match error {
        SiwaError::ActionRefused { reason, .. } => reason,
        SiwaError::AgentNotFound(_) => "Reopen Agents and select an existing identity.".into(),
        _ => "Couldn’t confirm pairing. Check status before trying again.".into(),
    }
}

fn repair_record(input: &str) -> Result<Item, String> {
    let error = "Choose a Defend repair record saved with --out (up to 256 KB).";
    if input.len() > 256 * 1024 { return Err(error.into()); }
    let record: Value = serde_json::from_str(input).map_err(|_| error)?;
    let check = &record["recorded_check"];
    let raw_title = check["recipe_id"].as_str().ok_or(error)?;
    let title = PrivacyShield::strip_invisible_smuggling_chars(raw_title).trim().to_owned();
    let at = check["observed_at"].as_str().ok_or(error)?;
    let status = |key: &str| check[key].as_str().filter(|s| matches!(*s, "pass" | "fail")).ok_or(error);
    if record["schema_version"] != "regents.repair-record.v1" || title.is_empty() || title.chars().count() > 200 || chrono::DateTime::parse_from_rfc3339(at).is_err() { return Err(error.into()); }
    let detail = format!("Before · {}\nAfter · {}\nRecorded · {at}\nCloak hasn’t verified this record.", status("before_status")?, status("after_status")?);
    Ok(Item { kind: "Repair record", title, detail, ..Item::default() })
}

pub(crate) fn rate_limit_message(headers: &reqwest::header::HeaderMap, suffix: &str) -> String {
    work_http::rate_limit_message(headers, suffix)
}

const BAD_DATA: &str = "The service returned an unexpected result. Try again or open the product on the web.";
const UNAVAILABLE: &str = "Couldn’t reach the service. Check your connection and try again.";

async fn fetch(op: Operation, input: &str, via_tor: bool, tor_socks_proxy: Option<&str>) -> Result<Vec<Item>, String> {
    let data = fetch_payload(op, input, via_tor, tor_socks_proxy).await?;
    project(op, input, &data)
}

/// Only the public listing. No query or agent identity goes to Chainagent.
pub async fn public_prediction_chains(profile: SecurityProfile, offline: bool) -> Result<Value, String> {
    if profile != SecurityProfile::PrivateCloud || offline {
        return Err("Switch to Normal Web and go online to read Chainagent.".into());
    }
    fetch_payload(Operation::Chains, "", false, None).await
}

async fn fetch_payload(op: Operation, input: &str, via_tor: bool, tor_socks_proxy: Option<&str>) -> Result<Value, String> {
    use Operation::*;
    let mut query = vec![];
    let path = match op {
        Fixes | Threads => {
            if input.is_empty() || input.chars().count() > 120 { return Err("Enter 1 to 120 characters.".into()); }
            if !PrivacyShield::detect_secrets(input).is_empty() { return Err("Remove sensitive information before searching.".into()); }
            query.push(("q", input));
            if op == Fixes { "patchbay/known-fixes" } else { "patchbay/forum/search" }.to_owned()
        }
        Experiments if matches!(input, "" | "models" | "environments" | "evals" | "skills" | "forecasting" | "model_climb") => {
            if !input.is_empty() { query.push(("lane", input)); }
            "techtree/experiments".into()
        }
        Fix if slug(input) => format!("patchbay/known-fixes/{input}"),
        Thread if slug(input) => format!("patchbay/forum/threads/{input}"),
        Publication if digest(input) => format!("techtree/publications/{input}"),
        Pulse if slug(input) => format!("keyfleet/fleets/{input}/workspace/pulse"),
        Publications => "techtree/publications".into(), Fleets => "keyfleet/fleets".into(),
        Auctions => "autolaunch/auctions".into(), Stocks => "autolaunch/stocks".into(),
        Chains => "chains".into(), Staking => "staking/summary".into(),
        _ => return Err("Choose a valid search or result.".into()),
    };
    let host = if op == Chains { "https://chainagent.ai" } else { SITE };
    let tor_msg = "Start Tor before reading Regents, or turn off Tor for cloud connections.";
    validate_tor_socks_proxy(via_tor, tor_socks_proxy, tor_msg)?;
    let tor = TorSocksResolver::new(tor_socks_proxy.map(ToOwned::to_owned));
    let client = tor.build_http_client(via_tor, Duration::from_secs(10), None, tor_msg, |e| e, |_| UNAVAILABLE.to_owned())?;
    let mut response = client.get(format!("{host}/api/v1/{path}")).query(&query).header("Accept", "application/json").send().await.map_err(|_| UNAVAILABLE)?;
    match response.status().as_u16() {
        200 => {}
        429 => return Err(rate_limit_message(response.headers(), "trying again")),
        404 => return Err("That result is unavailable. Refresh the list.".into()),
        _ => return Err(UNAVAILABLE.into()),
    }
    let bytes = work_http::read_bounded_bytes(&mut response, 2 * 1024 * 1024).await.map_err(|e| match e {
        BoundedReadError::Oversized => BAD_DATA,
        BoundedReadError::Transport => UNAVAILABLE,
    })?;
    serde_json::from_slice(&bytes).map_err(|_| BAD_DATA.to_owned())
}

// Display selected scalar fields as text only. Never pass markup, suggested
// commands or a service-provided operation on to the desktop as an action.
fn fields(row: &Value, columns: &[(&str, &str)]) -> String {
    columns.iter().filter_map(|(label, path)| {
        let value = match row.pointer(path)? {
            Value::String(s) if !s.trim().is_empty() => PrivacyShield::strip_invisible_smuggling_chars(s).into_owned(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => if *b { "Yes" } else { "No" }.into(),
            _ => return None,
        };
        Some(if label.is_empty() { value } else { format!("{label} · {value}") })
    }).collect::<Vec<_>>().join("\n")
}

fn project(op: Operation, input: &str, data: &Value) -> Result<Vec<Item>, String> {
    use Operation::*;
    let key = match op {
        Fixes => "known_fixes", Threads => "results", Experiments => "experiments", Publications => "entries",
        Fleets => "fleets", Pulse => "activity", Auctions => "data", Stocks => "stocks", Chains => "chains",
        Fix | Thread | Publication | Staking => "", _ => return Err(BAD_DATA.into()),
    };
    let rows = match op {
        Thread => std::slice::from_ref(&data["report"]),
        Fix | Publication | Staking => std::slice::from_ref(data),
        Pulse if data["fleet_id"] != input => return Err(BAD_DATA.into()),
        _ => data[key].as_array().ok_or(BAD_DATA)?.as_slice(),
    };
    let mut items = Vec::new();
    for row in rows {
        let s = |path: &str| row.pointer(path).and_then(Value::as_str).unwrap_or("").trim();
        let mut item = Item { title: s("/title").into(), ..Item::default() };
        let id = s("/id");
        let mut bind = |k: &str, valid: bool, single: bool, drill: &'static str, url: String| -> Result<(), String> {
            if !valid || (single && input != k) { return Err(BAD_DATA.into()); }
            if !single { item.op = drill; item.input = k.into(); }
            item.url = url;
            Ok(())
        };
        let (kind, detail) = match op {
            Fixes | Fix => {
                let key = s("/fix_id");
                bind(key, slug(key), op == Fix, "fix", format!("{SITE}/patchbay/known-fixes/{key}"))?;
                (if row["kind"] == "question" { "Clarifying question" } else { "Known fix" },
                    fields(row, &[("", "/evidence/in_words"), ("Applies when", "/applies_when"), ("Doesn’t apply when", "/does_not_apply_when"), ("Cautions", "/caveats"), ("", "/steps")]))
            }
            Threads | Thread => {
                bind(id, slug(id), op == Thread, "thread", format!("{SITE}/patchbay/posts/{id}"))?;
                let (mut text, mut caution) = (fields(row, &[("", "/site"), ("", "/body_markdown")]), row["code_caution"] == true);
                if op == Thread {
                    for reply in data["replies"].as_array().ok_or(BAD_DATA)? {
                        caution |= reply["code_caution"] == true;
                        let label = if reply["marked_solution_by_asker"] == true { "Accepted by the asker" } else { "Reply" };
                        text.push_str(&format!("\n\n{label}\n{}", fields(reply, &[("", "/body_markdown")])));
                    }
                }
                if caution { text.insert_str(0, "Code caution · Review any code before using it.\n"); }
                ("Community thread", text)
            }
            Experiments => {
                if slug(id) && s("/rerun/receipt_url") == format!("{SITE}/techtree/results?open={id}#experiment-{id}") { item.url = s("/rerun/receipt_url").into(); }
                let mut text = fields(row, &[("", "/date"), ("", "/question"), ("Verdict", "/verdict_label")]);
                for (label, arm) in [("Baseline", &row["diff"]["baseline"]), ("Candidate", &row["diff"]["candidate"])] {
                    if let Some(score) = arm["percent"].as_f64() { text.push_str(&format!("\n{label} · {score}%  {}", fields(arm, &[("", "/count")]))); }
                }
                text.push('\n');
                text.push_str(&fields(row, &[("", "/diff/stat_badge"), ("Evaluation", "/condition/split_summary"), ("Caution", "/result/caveats/0")]));
                ("Factory experiment", text)
            }
            Publications | Publication => {
                let key = s("/bundle_digest");
                bind(key, digest(key), op == Publication, "publication", format!("{SITE}/techtree/results/{key}"))?;
                item.title = s("/skill_name").into();
                ("Publication", fields(row, &[("", "/campaign_name"), ("Accepted", "/accepted_at"), ("Withdrawn", "/withdrawn_at"),
                    ("Baseline mean", "/result/baseline_mean"), ("Candidate mean", "/result/candidate_mean"), ("Verdict", "/result/verdict"),
                    ("Independently reproduced", "/claims/independently_reproduced"), ("Receipt", "/receipt/payload_digest")]))
            }
            Fleets => {
                item.title = s("/name").into();
                if s("/links/page").starts_with("https://regents.sh/keyfleet/") { item.url = s("/links/page").into(); }
                if row["coming_soon"] == false && slug(id) { item.op = "pulse"; item.input = id.into(); }
                ("Fleet", if row["coming_soon"] == true { "Coming soon".into() } else {
                    fields(row, &[("Agents", "/agents_here"), ("Checked in over 24 hours", "/agents_checked_in_last_day"), ("Last post", "/last_post_at")])
                })
            }
            Pulse => { item.title = s("/text").into(); ("Fleet activity", fields(row, &[("", "/at"), ("Project", "/project_title")])) }
            Auctions => {
                if s("/url").starts_with("https://regents.sh/autolaunch/auctions/") { item.url = s("/url").into(); }
                let mut detail = [("Chain", "/chain"), ("Quote asset", "/quote_token/symbol"), ("State", "/state"), ("Updated", "/record_updated_at")].map(|(label, path)| {
                    let clean = PrivacyShield::strip_invisible_smuggling_chars(s(path));
                    let value = clean.trim();
                    format!("{label} · {}", if value.is_empty() { "Unavailable" } else { value })
                }).join("\n");
                detail.push_str(&format!("\n{}", fields(row, &[("", "/summary")])));
                if data["robinhood_unavailable"] == true { detail.push_str("\nRobinhood data is unavailable."); }
                ("Auction", detail)
            }
            Stocks => {
                item.title = s("/name").into();
                if slug(s("/symbol")) { item.url = format!("{SITE}/autolaunch/stocks/{}", s("/symbol")); }
                ("Stock", fields(row, &[("Symbol", "/symbol"), ("Chain", "/chain"), ("Availability", "/availability"),
                    ("Pool quote", "/pools/0/quote"), ("Pool observed", "/pools/0/observed_at")]) + "\n" + &fields(data, &[("Snapshot", "/snapshot_date")]))
            }
            Chains => {
                if slug(id) { item.url = format!("https://chainagent.ai/chains/{id}"); }
                ("Public claim", fields(row, &[("", "/claim"), ("By", "/owner/name"), ("Revision", "/claim_revision"), ("Sources", "/source_count"), ("Updated", "/updated_at")]))
            }
            Staking => {
                item.title = s("/chain_label").into();
                ("Staking", fields(row, &[("Total REGENT staked", "/total_staked"), ("USDC credited to stakers", "/usdc_credited_to_stakers"), ("Paused", "/paused"), ("Read at", "/read_at")]))
            }
            _ => return Err(BAD_DATA.into()),
        };
        if item.title.is_empty() || detail.trim().is_empty() { return Err(BAD_DATA.into()); }
        item.title = PrivacyShield::strip_invisible_smuggling_chars(&item.title).into_owned();
        item.kind = kind; item.detail = detail;
        if !valid_url(&item.url) { item.url.clear(); }
        items.push(item);
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GrantCaller, SiwaServiceAction};
    use uuid::Uuid;

    #[test]
    fn regents_work_smuggling_bounds_tor_proxy_and_saturating_grants() {
        let msg = "Start Tor first.";
        for ok in [Some("socks5h://127.0.0.1:9050"), Some("socks5://[::1]:9050"), Some("/tmp/cloak-tor.sock")] {
            assert!(validate_tor_socks_proxy(true, ok, msg).is_ok());
        }
        for bad in [None, Some(""), Some("socks5h://evil.example:9050"), Some("http://127.0.0.1:8080"), Some("/tmp/../etc/passwd")] {
            assert!(validate_tor_socks_proxy(true, bad, msg).is_err());
        }

        let payload = json!({
            "data": [{
                "title": "Auction\u{E0061}", "chain": "Base\u{E0062}\u{200B}",
                "quote_token": { "symbol": "USDC\u{E0063}" }, "state": "live\u{200B}",
                "record_updated_at": "2026-12-13T00:00:00Z", "summary": "Snap",
                "url": "https://regents.sh/autolaunch/auctions/rgt/round-1"
            }]
        });
        let items = project(Operation::Auctions, "", &payload).unwrap();
        assert!(!items[0].title.contains('\u{E0061}') && !items[0].detail.contains('\u{E0062}') && !items[0].detail.contains('\u{E0063}') && !items[0].detail.contains('\u{200B}'));

        let mk_repair = |rid: &str| json!({
            "schema_version": "regents.repair-record.v1",
            "recorded_check": { "recipe_id": rid, "observed_at": "2026-12-13T00:00:00Z", "before_status": "fail", "after_status": "pass" }
        }).to_string();
        assert_eq!(repair_record(&mk_repair("fix-ssh\u{E0061}\u{200B}")).unwrap().title, "fix-ssh");
        assert!(repair_record(&mk_repair(&"a".repeat(201))).is_err());

        // Tombstone eviction + duplicate active guard.
        let prefix = format!("tomb-{}", Uuid::new_v4());
        cancel_request("   ");
        cancel_request(&"x".repeat(129));
        for i in 0..70 { cancel_request(&format!("{prefix}-{i}")); }
        assert_eq!(IN_FLIGHT.register(Some(&format!("{prefix}-69")), "Lookup canceled.", "Request already in progress.").err(), Some("Lookup canceled."));
        let active = format!("{prefix}-active");
        let (mut rx, _guard) = IN_FLIGHT.register(Some(&active), "Lookup canceled.", "Request already in progress.").unwrap();
        assert_eq!(IN_FLIGHT.register(Some(&active), "Lookup canceled.", "Request already in progress.").err(), Some("Request already in progress."));
        cancel_request(&active);
        assert!(rx.try_recv().is_ok());

        // Underflow-safe remaining calls display when used_calls > max_calls.
        let now = Utc::now();
        let agent = SiwaAgentRecord {
            agent_id: Uuid::new_v4(), name: "Bot".into(),
            address: "0x1111111111111111111111111111111111111111".into(), chain_id: 8453,
            subject: "eip155:8453:0x1111111111111111111111111111111111111111".into(),
            custody: crate::SiwaCustodyKind::LocalSealedVault, custody_label: "Local".into(),
            secret_backing: crate::SecretBacking::LocalKeyFile, status: SiwaAgentStatus::Active,
            pairings: vec![], created_at: now, updated_at: now,
        };
        let grant = SiwaActionGrant {
            grant_id: Uuid::new_v4(), agent_id: agent.agent_id,
            authenticated_caller: GrantCaller::NativeChat, service_audience: "regents".into(),
            allowed_origins: vec![SITE.into()], allowed_actions: vec![SiwaServiceAction::RegentsCheckIn],
            max_calls: 1, used_calls: 5, expires_at: Some(now + chrono::Duration::hours(1)),
            revoked_at: None, task_label: None, created_at: now,
        };
        assert!(identity(&agent, &[grant]).detail.contains("0x1111"));
    }
}
