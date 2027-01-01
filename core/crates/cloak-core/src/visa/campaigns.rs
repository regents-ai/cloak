//! Visa CLI 5.1.2 campaign posting, status inspection, and entry settlement/closure.
//! Every write revalidates live `PolicyEpochStore` + `ApprovalBindingV3` with idempotency persistence.
use super::runtime::{Account, Client, Response, protocol_error, response_meta};
use super::tasks::{Outcome, VisaBindingSpec, extract_action_props, revalidate_visa_binding};
use super::{Request, change_in, invalid, key, text_scan_clean};
use crate::approval_contract::ApprovalStage;
use crate::taskmarket::{TaskmarketConfig, TaskmarketError};
use crate::taskmarket_tempo::with_taskmarket_lock;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io, path::Path};
use uuid::Uuid;

const MIN_ENTRY_PRICE_MICROS: u64 = 1_000;
const MAX_CAMPAIGN_ENTRIES: u64 = 1_000_000;
const MAX_CAMPAIGN_HOURS: u32 = 365 * 24;
const MAX_DESC_CHARS: usize = 10_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CampaignVisibility {
    #[default]
    Public,
    Unlisted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerAccess {
    #[default]
    VerifiedOnly,
    AnyWorker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CampaignManageKind {
    SettleEntries,
    RejectEntries,
    CloseCampaign,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CampaignDraft {
    pub description: String,
    pub entry_price_micros: u64,
    pub entries: u64,
    pub duration_hours: u32,
    #[serde(default)]
    pub visibility: CampaignVisibility,
    #[serde(default)]
    pub worker_access: WorkerAccess,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CampaignManageSpec {
    pub task_id: String,
    pub action: CampaignManageKind,
    #[serde(default)]
    pub workers: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CampaignRecord {
    pub id: Uuid,
    pub project: String,
    pub task_id: Option<String>,
    pub task_url: Option<String>,
    pub description_preview: String,
    pub entry_price_micros: u64,
    pub entries: u64,
    pub total_budget_micros: u64,
    pub duration_hours: u32,
    pub visibility: CampaignVisibility,
    pub worker_access: WorkerAccess,
    pub outcome: Outcome,
    #[serde(default)]
    pub closed: bool,
    pub updated: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    agent: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    wallet: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    digest: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CampaignSummary {
    #[serde(flatten)]
    pub record: CampaignRecord,
    #[serde(default)]
    pub matches_account: bool,
}

impl CampaignRecord {
    pub(crate) fn redact(mut self, account: Option<&Account>) -> CampaignSummary {
        let matches_account =
            account.is_some_and(|a| self.agent == a.agent && self.wallet == a.wallet);
        self.agent.clear();
        self.wallet.clear();
        self.digest.clear();
        CampaignSummary {
            record: self,
            matches_account,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CampaignProgress {
    pub entries: Option<u64>,
    pub paid: u64,
    pub waiting: u64,
    pub rejected: u64,
    pub price_micros: Option<u64>,
    pub budget_micros: Option<u64>,
    pub held_micros: Option<u64>,
    pub returned_micros: Option<u64>,
    pub ended: bool,
    pub decide_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CampaignEntry {
    pub worker: String,
    pub status: String,
    pub submitted_at: Option<String>,
    pub work_summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CampaignDetail {
    pub task_id: String,
    pub task_url: Option<String>,
    pub progress: Option<CampaignProgress>,
    pub entries: Vec<CampaignEntry>,
    pub summary: Option<String>,
}

pub(crate) fn format_usd_decimal(micros: u64) -> String {
    let raw = format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000);
    let trimmed = raw.trim_end_matches('0');
    if let Some(whole) = trimmed.strip_suffix('.') {
        format!("{whole}.00")
    } else if trimmed.split_once('.').is_some_and(|(_, f)| f.len() == 1) {
        format!("{trimmed}0")
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn valid_public_task_url(raw: Option<&str>) -> Option<String> {
    let url = reqwest::Url::parse(raw?.trim()).ok()?;
    let host = url.host_str()?;
    let ok = url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && host != "localhost"
        && !host.ends_with(".local");
    ok.then(|| url.to_string())
}

fn ensure_prod_account(account: &Account) -> io::Result<()> {
    let ok = crate::vault::is_valid_evm_address(&account.wallet)
        && matches!(
            account.directory.as_str(),
            "production" | "https://agenticdirectory.visa.com"
        );
    if !ok {
        return Err(invalid(
            "Visa has not confirmed the production directory and wallet for this agent.",
        ));
    }
    Ok(())
}

fn build_post_args(draft: &CampaignDraft, private_terms: &[String]) -> io::Result<(Value, u64)> {
    let desc = draft.description.trim();
    if desc.is_empty() || desc.chars().count() > MAX_DESC_CHARS {
        return Err(invalid("Enter a campaign brief up to 10,000 characters."));
    }
    if draft.entry_price_micros < MIN_ENTRY_PRICE_MICROS {
        return Err(invalid("Each campaign entry must pay at least 0.001 OUSD."));
    }
    if !(1..=MAX_CAMPAIGN_ENTRIES).contains(&draft.entries) {
        return Err(invalid("Choose between 1 and 1,000,000 campaign entries."));
    }
    if !(1..=MAX_CAMPAIGN_HOURS).contains(&draft.duration_hours) {
        return Err(invalid(
            "Choose a campaign duration between 1 hour and 365 days.",
        ));
    }
    let total = draft
        .entry_price_micros
        .checked_mul(draft.entries)
        .ok_or_else(|| invalid("Campaign total budget exceeds the supported range."))?;
    let mut tags = Vec::new();
    for tag in draft
        .tags
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .take(32)
    {
        if tag.len() > 200 || !text_scan_clean(tag, 200, private_terms, &[]) {
            return Err(invalid(
                "Remove sensitive or invalid text from campaign tags.",
            ));
        }
        tags.push(tag.to_owned());
    }
    if !text_scan_clean(desc, MAX_DESC_CHARS * 4, private_terms, &[]) {
        return Err(invalid(
            "Remove sensitive data or untrusted instructions from the campaign brief.",
        ));
    }
    let reward = format_usd_decimal(total);
    let vis = match draft.visibility {
        CampaignVisibility::Public => "public",
        CampaignVisibility::Unlisted => "unlisted",
    };
    let req_ver = match draft.worker_access {
        WorkerAccess::VerifiedOnly => "tap:identity:verified",
        WorkerAccess::AnyWorker => "none",
    };
    let args = json!({
        "description": desc, "reward": reward, "max": reward,
        "duration_seconds": u64::from(draft.duration_hours) * 3600,
        "mode": "campaign", "entries": draft.entries,
        "visibility": vis, "require_verified": req_ver, "tags": tags,
    });
    Ok((args, total))
}

fn reserve_campaign(
    data_dir: &Path,
    request: &Request,
    account: &Account,
    draft: &CampaignDraft,
    allowed: &(dyn Fn() -> bool + Send + Sync),
) -> io::Result<(CampaignRecord, Value)> {
    let (dir, project) = (data_dir.join("taskmarket"), key(request.project));
    with_taskmarket_lock(&dir, || {
        let cfg: TaskmarketConfig =
            crate::taskmarket::load_json_or_default(&dir.join("config.json"))?;
        if cfg.paused {
            return Err(TaskmarketError::InvalidState(
                "Taskmarket is paused.".into(),
            ));
        }
        Ok(change_in(data_dir, true, |j| {
            let bound = j
                .binding
                .as_ref()
                .is_some_and(|a| a.agent == account.agent && a.wallet == account.wallet);
            if !allowed() || !j.enabled || j.disclosure != Some(super::DISCLOSURE) || !bound {
                return Err(invalid(
                    "Visa connection changed. Refresh Overview before posting.",
                ));
            }
            let (args, total) = build_post_args(draft, &cfg.private_terms)?;
            let digest = crate::jcs::sha256_prefixed_jcs(&args).map_err(|_| protocol_error())?;
            revalidate_visa_binding(
                data_dir,
                request,
                &VisaBindingSpec {
                    op_kind: "visa.post_campaign",
                    stage: ApprovalStage::FinalPublish,
                    destination: "visa:taskmarket:post:campaign",
                    payload_digest: &digest,
                    max_cost_micro_usd: total,
                    currency: "OUSD",
                },
            )?;
            let now = Utc::now().timestamp();
            let rec = if let Some(op_id) = request.operation {
                let old = j
                    .campaigns
                    .iter_mut()
                    .find(|c| {
                        c.id == op_id
                            && c.project == project
                            && c.agent == account.agent
                            && c.wallet == account.wallet
                    })
                    .ok_or_else(|| invalid("The original campaign request is unavailable."))?;
                if old.outcome != Outcome::Waiting || old.digest != digest {
                    return Err(invalid(
                        "Campaign details changed. Check the original campaign first.",
                    ));
                }
                (old.outcome, old.updated) = (Outcome::Unknown, now);
                old.clone()
            } else {
                let rec = CampaignRecord {
                    id: Uuid::new_v4(),
                    project: project.clone(),
                    task_id: None,
                    task_url: None,
                    description_preview: draft.description.trim().chars().take(120).collect(),
                    entry_price_micros: draft.entry_price_micros,
                    entries: draft.entries,
                    total_budget_micros: total,
                    duration_hours: draft.duration_hours,
                    visibility: draft.visibility,
                    worker_access: draft.worker_access,
                    outcome: Outcome::Unknown,
                    closed: false,
                    updated: now,
                    agent: account.agent.clone(),
                    wallet: account.wallet.clone(),
                    digest,
                };
                j.campaigns.insert(0, rec.clone());
                j.campaigns.truncate(128);
                j.record(&project, "Campaign post requested via Visa");
                rec
            };
            Ok((rec, args))
        }))
    })
    .map_err(|_| invalid("Check Taskmarket pause state before posting a campaign."))?
}

fn apply_campaign_reply(
    data_dir: &Path,
    project: &str,
    op_id: Uuid,
    envelope: &Value,
) -> io::Result<Response> {
    let ans = envelope
        .get("operation")
        .filter(|o| o.is_object())
        .unwrap_or(envelope);
    let field = |k: &str| ans.get(k).unwrap_or(&envelope[k]);
    if [envelope, ans].iter().any(|r| {
        r.get("idempotency_key")
            .is_some_and(|id| id != &op_id.to_string())
    }) {
        return Err(invalid(
            "Visa returned a different campaign operation. Check status first.",
        ));
    }
    let res = ans.get("result").unwrap_or(ans);
    let task_id = res["task_id"]
        .as_str()
        .or(ans["task_id"].as_str())
        .or_else(|| res.pointer("/task/id").and_then(Value::as_str))
        .or(res["id"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let task_url = valid_public_task_url(res["task_url"].as_str().or(ans["task_url"].as_str()));
    let outcome = if task_id.is_some() && (field("turn") == "done" || res["status"] == "open") {
        Outcome::Submitted
    } else if field("code") == "owner_declined" && field("next") == "stop" {
        Outcome::Declined
    } else if field("next") == "call_again" && field("turn") == "owner" {
        Outcome::Waiting
    } else {
        Outcome::Unknown
    };
    let final_outcome = change_in(data_dir, true, |j| {
        let saved = j
            .campaigns
            .iter_mut()
            .find(|c| c.id == op_id)
            .ok_or_else(protocol_error)?;
        if task_id.is_some() {
            saved.task_id = task_id.clone();
        }
        if task_url.is_some() {
            saved.task_url = task_url.clone();
        }
        if !matches!(saved.outcome, Outcome::Submitted | Outcome::Declined) {
            (saved.outcome, saved.updated) = (outcome, Utc::now().timestamp());
        }
        let out = saved.outcome;
        match out {
            Outcome::Submitted => j.record(project, "Campaign posted on Taskmarket"),
            Outcome::Declined => j.record(project, "Campaign post declined in Visa"),
            Outcome::Waiting | Outcome::Unknown => {}
        }
        Ok(out)
    })?;
    Ok(response_meta(envelope, final_outcome == Outcome::Waiting))
}

pub(crate) async fn post_campaign(
    data_dir: &Path,
    client: &mut Client<'_>,
    request: &Request,
    account: &Account,
    draft: &CampaignDraft,
    allowed: &(dyn Fn() -> bool + Send + Sync),
) -> io::Result<Response> {
    ensure_prod_account(account)?;
    let guide = client
        .tool(
            "discover",
            json!({"guide": "taskmarket", "agent": account.agent}),
        )
        .await?;
    let props = extract_action_props(&guide, "post")
        .ok_or_else(|| invalid("Visa CLI did not advertise campaign posting. Update to 5.1.2."))?;
    if !props.contains_key("description") || !props.contains_key("reward") {
        return Err(invalid("Visa did not confirm the campaign post format."));
    }
    client.require_tool("act")?;
    let (rec, args) = reserve_campaign(data_dir, request, account, draft, allowed)?;
    let envelope = client
        .tool(
            "act",
            json!({
                "agent": account.agent, "service": "taskmarket", "action": "post",
                "idempotency_key": rec.id, "args": args,
            }),
        )
        .await?;
    apply_campaign_reply(data_dir, &key(request.project), rec.id, &envelope)
}

pub(crate) async fn check_campaign(
    data_dir: &Path,
    client: &mut Client<'_>,
    request: &Request,
    account: &Account,
) -> io::Result<Response> {
    let project = key(request.project);
    let op_id = request
        .operation
        .ok_or_else(|| invalid("Choose a campaign to check."))?;
    change_in(data_dir, false, |j| {
        j.campaigns
            .iter()
            .find(|c| {
                c.id == op_id
                    && c.project == project
                    && c.agent == account.agent
                    && c.wallet == account.wallet
            })
            .map(|_| ())
            .ok_or_else(|| invalid("Reconnect the original Visa agent to check this campaign."))
    })?;
    let envelope = client
        .tool(
            "status",
            json!({"agent": account.agent, "operation": op_id, "full": true}),
        )
        .await?;
    apply_campaign_reply(data_dir, &project, op_id, &envelope)
}

pub(crate) async fn campaign_status(
    client: &mut Client<'_>,
    account: &Account,
    task_id: &str,
) -> io::Result<Response> {
    let clean_id = task_id.trim();
    if clean_id.is_empty() || clean_id.len() > 128 {
        return Err(invalid("Choose a posted campaign to inspect."));
    }
    let page = client.tool("read", json!({
        "agent": account.agent, "service": "taskmarket", "action": "status", "args": {"task_id": clean_id},
    })).await?;
    let body = page.get("result").or(page.get("data")).unwrap_or(&page);
    let u64_str = |o: &Value, k: &str| o[k].as_str().and_then(|s| s.parse().ok()).or(o[k].as_u64());
    let progress = body
        .get("campaign")
        .filter(|c| c.is_object())
        .map(|c| CampaignProgress {
            entries: c["entries"].as_u64(),
            paid: c["paid"].as_u64().unwrap_or(0),
            waiting: c["waiting"].as_u64().unwrap_or(0),
            rejected: c["rejected"].as_u64().unwrap_or(0),
            price_micros: u64_str(c, "price_micros"),
            budget_micros: u64_str(c, "budget_micros"),
            held_micros: u64_str(c, "held_micros"),
            returned_micros: u64_str(c, "returned_micros"),
            ended: c["ended"] == true,
            decide_by: c["decide_by"].as_str().map(str::to_owned),
        });
    let entries =
        body["submissions"]
            .as_array()
            .into_iter()
            .flatten()
            .take(100)
            .filter_map(|row| {
                let worker = row["worker"]
                    .as_str()
                    .or(row["workerAddress"].as_str())?
                    .to_owned();
                let files_count = row["work"].as_array().map_or(0, Vec::len);
                let work_summary = row["text"].as_str().map(str::trim).filter(|s| !s.is_empty())
            .map(|t| t.chars().take(160).collect())
            .unwrap_or_else(|| if files_count > 0 {
                format!("{files_count} attached file(s) — review on Taskmarket before paying")
            } else {
                "Submitted entry — review on Taskmarket before paying".into()
            });
                Some(CampaignEntry {
                    worker,
                    status: row["status"].as_str().unwrap_or("submitted").to_owned(),
                    submitted_at: row["submitted_at"].as_str().map(str::to_owned),
                    work_summary,
                })
            })
            .collect();
    let summary = body["say"]
        .as_str()
        .or(body["message"].as_str())
        .map(str::to_owned);
    Ok(Response {
        campaign_detail: Some(CampaignDetail {
            task_id: clean_id.to_owned(),
            task_url: valid_public_task_url(body["task_url"].as_str()),
            progress,
            entries,
            summary: summary.clone(),
        }),
        message: summary,
        ..Response::default()
    })
}

pub(crate) async fn manage_campaign(
    data_dir: &Path,
    client: &mut Client<'_>,
    request: &Request,
    account: &Account,
    spec: &CampaignManageSpec,
) -> io::Result<Response> {
    ensure_prod_account(account)?;
    let task_id = spec.task_id.trim();
    if task_id.is_empty() || task_id.len() > 128 {
        return Err(invalid("Choose a posted campaign first."));
    }
    let (action_name, log_label) = match spec.action {
        CampaignManageKind::SettleEntries => ("settle_entries", "Campaign entries paid"),
        CampaignManageKind::RejectEntries => ("reject_entries", "Campaign entries rejected"),
        CampaignManageKind::CloseCampaign => ("close_campaign", "Campaign close requested"),
    };
    let workers: Vec<String> = spec
        .workers
        .iter()
        .map(|w| w.trim().to_owned())
        .filter(|w| !w.is_empty())
        .collect();
    let args = match spec.action {
        CampaignManageKind::CloseCampaign => json!({"task_id": task_id}),
        CampaignManageKind::SettleEntries | CampaignManageKind::RejectEntries => {
            if !(1..=50).contains(&workers.len())
                || !workers
                    .iter()
                    .all(|w| crate::vault::is_valid_evm_address(w))
            {
                return Err(invalid(
                    "Select one or more valid worker addresses before continuing.",
                ));
            }
            json!({"task_id": task_id, "workers": workers})
        }
    };
    let digest =
        crate::jcs::sha256_prefixed_jcs(&(action_name, &args)).map_err(|_| protocol_error())?;
    let destination = format!("visa:taskmarket:{action_name}:{task_id}");
    revalidate_visa_binding(
        data_dir,
        request,
        &VisaBindingSpec {
            op_kind: "visa.manage_campaign",
            stage: ApprovalStage::Execute,
            destination: &destination,
            payload_digest: &digest,
            max_cost_micro_usd: 0,
            currency: "OUSD",
        },
    )?;
    client.require_tool("act")?;
    let op_id = request.operation.unwrap_or_else(Uuid::new_v4);
    let envelope = client
        .tool(
            "act",
            json!({
                "agent": account.agent, "service": "taskmarket", "action": action_name,
                "idempotency_key": op_id, "args": args,
            }),
        )
        .await?;
    let ans = envelope
        .get("operation")
        .filter(|o| o.is_object())
        .unwrap_or(&envelope);
    let waiting = ans["next"] == "call_again" && ans["turn"] == "owner";
    let project = key(request.project);
    let _ = change_in(data_dir, true, |j| {
        if spec.action == CampaignManageKind::CloseCampaign && !waiting && ans["code"].is_null() {
            if let Some(rec) = j
                .campaigns
                .iter_mut()
                .find(|c| c.task_id.as_deref() == Some(task_id))
            {
                (rec.closed, rec.updated) = (true, Utc::now().timestamp());
            }
        }
        j.record(&project, log_label);
        Ok(())
    });
    Ok(response_meta(&envelope, waiting))
}
