//! Headless Taskmarket lookup parsing, submission/queue decoders, phase/chain labels,
//! and deliverable revision formatting for `cloak-pack-work-markets`.

use cloak_core::taskmarket::{
    OpKind, OpPhase, PrepareOpRequest, StagedArtifact, TASKMARKET_NETWORKS,
    validate_taskmarket_path_id,
};
use cloak_pack_sdk::json_util::vs;
use cloak_pack_sdk::path_safety::format_bytes;
use serde_json::Value;

pub fn is_hex_id(raw: &str) -> bool {
    let hex = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X"));
    hex.is_some_and(|h| (32..=64).contains(&h.len()) && h.bytes().all(|b| b.is_ascii_hexdigit()))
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
            .or_else(|| tokens.find(|s| is_hex_id(s)))?;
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
