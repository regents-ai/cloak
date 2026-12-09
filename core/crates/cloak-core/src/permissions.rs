//! Personal Permission Center (`<data_dir>/permissions/{grants,audit}.json`, owner-only `0600`).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;

use crate::ai_profile::AiProfileCategory;
use crate::storage::{make_owner_only_dir, write_owner_only_atomically};
use crate::task_grant::{GrantDecision, GrantEvaluationRequest, TaskGrant};

const MAX_PERMISSION_AUDIT_ENTRIES: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextPermissionScope {
    ReadLibraryFiles,
    ReadAiProfile,
    ReadMemory,
    ReadProjects,
    WriteDrafts,
    ReadFinancialInfo,
    ExternalPublication,
}

impl ContextPermissionScope {
    pub const ALL: [Self; 7] = [
        Self::ReadLibraryFiles, Self::ReadAiProfile, Self::ReadMemory, Self::ReadProjects,
        Self::WriteDrafts, Self::ReadFinancialInfo, Self::ExternalPublication,
    ];

    pub const fn is_hard_blocked(self) -> bool {
        matches!(self, Self::ReadFinancialInfo | Self::ExternalPublication)
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::ReadLibraryFiles => "Read approved library files",
            Self::ReadAiProfile => "Read Portable AI Profile",
            Self::ReadMemory => "Read local memory",
            Self::ReadProjects => "Read saved projects",
            Self::WriteDrafts => "Write drafts to approved output",
            Self::ReadFinancialInfo => "Read financial & wallet info",
            Self::ExternalPublication => "Publish or post externally",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadLibraryFiles => "read_library_files",
            Self::ReadAiProfile => "read_ai_profile",
            Self::ReadMemory => "read_memory",
            Self::ReadProjects => "read_projects",
            Self::WriteDrafts => "write_drafts",
            Self::ReadFinancialInfo => "read_financial_info",
            Self::ExternalPublication => "external_publication",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "read_library_files" | "library" => Some(Self::ReadLibraryFiles),
            "read_ai_profile" | "profile" => Some(Self::ReadAiProfile),
            "read_memory" | "memory" => Some(Self::ReadMemory),
            "read_projects" | "projects" => Some(Self::ReadProjects),
            "write_drafts" | "drafts" => Some(Self::WriteDrafts),
            "read_financial_info" | "financial" => Some(Self::ReadFinancialInfo),
            "external_publication" | "publish" => Some(Self::ExternalPublication),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionDuration {
    Once,
    OneHour,
    UntilRevoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionGrant {
    pub id: Uuid,
    pub app_id: Uuid,
    pub app_name: String,
    pub scope: ContextPermissionScope,
    pub duration: PermissionDuration,
    pub granted_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub remaining_uses: Option<u32>,
    #[serde(default)]
    pub allowed_profile_categories: Vec<AiProfileCategory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_output_folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inference_budget_micro_usd: Option<u64>,
    #[serde(default)]
    pub inference_spent_micro_usd: u64,
}

impl PermissionGrant {
    pub fn remaining_inference_budget_micro_usd(&self) -> Option<u64> {
        self.inference_budget_micro_usd.map(|cap| cap.saturating_sub(self.inference_spent_micro_usd))
    }

    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        !self.scope.is_hard_blocked()
            && self.expires_at.is_none_or(|exp| now < exp)
            && self.remaining_uses.is_none_or(|uses| uses > 0)
            && self.remaining_inference_budget_micro_usd().is_none_or(|rem| rem > 0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionAuditEntry {
    pub id: Uuid,
    pub timestamp: DateTime<Utc>,
    pub app_id: Uuid,
    pub app_name: String,
    pub scope: ContextPermissionScope,
    pub decision: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionCheckOutcome {
    Allowed { grant: PermissionGrant },
    HardBlocked { reason: String },
    NeedsPrompt,
}

fn load_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn persist_json<T: Serialize>(path: &Path, val: &T) {
    if let Some(parent) = path.parent() {
        let _ = make_owner_only_dir(parent);
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(val) {
        let _ = write_owner_only_atomically(path, &bytes);
    }
}

pub struct PermissionCenter {
    grants_path: PathBuf,
    task_grants_path: PathBuf,
    audit_path: PathBuf,
    grants: Vec<PermissionGrant>,
    task_grants: Vec<TaskGrant>,
    audit: Vec<PermissionAuditEntry>,
    active_budget_holds: HashMap<Uuid, (Uuid, u64)>,
}

impl PermissionCenter {
    pub fn open(data_dir: &Path) -> Self {
        let dir = data_dir.join("permissions");
        let (grants_path, task_grants_path, audit_path) = (dir.join("grants.json"), dir.join("task-grants.json"), dir.join("audit.json"));
        let grants = load_json_or_default(&grants_path);
        let task_grants = load_json_or_default(&task_grants_path);
        let audit = load_json_or_default(&audit_path);
        Self { grants_path, task_grants_path, audit_path, grants, task_grants, audit, active_budget_holds: HashMap::new() }
    }

    pub fn register_task_grant(&mut self, grant: TaskGrant) -> TaskGrant {
        self.task_grants.retain(|g| g.grant_id != grant.grant_id);
        self.task_grants.insert(0, grant.clone());
        persist_json(&self.task_grants_path, &self.task_grants);
        grant
    }

    pub fn list_task_grants(&self, now: DateTime<Utc>) -> Vec<TaskGrant> {
        self.task_grants.iter().filter(|g| g.is_active(now)).cloned().collect()
    }

    pub fn revoke_task_grant(&mut self, grant_id: Uuid, now: DateTime<Utc>) -> bool {
        let Some(g) = self.task_grants.iter_mut().find(|g| g.grant_id == grant_id) else { return false };
        g.revoked_at = Some(now);
        persist_json(&self.task_grants_path, &self.task_grants);
        true
    }

    pub fn evaluate_task_grant(&self, grant_id: Uuid, req: &GrantEvaluationRequest, now: DateTime<Utc>) -> GrantDecision {
        match self.task_grants.iter().find(|g| g.grant_id == grant_id) {
            Some(g) => g.evaluate(req, now),
            None => GrantDecision::Denied { code: "grant_not_found".into(), reason: "No matching task grant found.".into() },
        }
    }

    pub fn list_active_grants(&mut self, now: DateTime<Utc>) -> Vec<PermissionGrant> {
        let before = self.grants.len();
        self.grants.retain(|g| g.is_active(now));
        if self.grants.len() != before {
            persist_json(&self.grants_path, &self.grants);
        }
        self.grants.clone()
    }

    pub fn list_audit(&self) -> Vec<PermissionAuditEntry> {
        let mut out = self.audit.clone();
        out.sort_by_key(|a| std::cmp::Reverse(a.timestamp));
        out
    }

    pub fn check_and_consume(&mut self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope, now: DateTime<Utc>) -> PermissionCheckOutcome {
        if scope.is_hard_blocked() {
            let reason = format!("{} is permanently hard-blocked by Cloak's Personal Permission Center.", scope.title());
            self.record_audit(app_id, app_name, scope, "hard_blocked", &reason);
            return PermissionCheckOutcome::HardBlocked { reason };
        }
        self.grants.retain(|g| g.is_active(now));
        if let Some(pos) = self.grants.iter().position(|g| g.app_id == app_id && g.scope == scope && g.is_active(now)) {
            let grant = self.grants[pos].clone();
            if let Some(rem) = self.grants[pos].remaining_uses {
                if rem <= 1 { self.grants.remove(pos); } else { self.grants[pos].remaining_uses = Some(rem - 1); }
                persist_json(&self.grants_path, &self.grants);
            }
            self.record_audit(app_id, app_name, scope, "allowed", "Active permission grant matched.");
            return PermissionCheckOutcome::Allowed { grant };
        }
        PermissionCheckOutcome::NeedsPrompt
    }

    pub fn grant(
        &mut self,
        app_id: Uuid,
        app_name: impl Into<String>,
        scope: ContextPermissionScope,
        duration: PermissionDuration,
        allowed_profile_categories: Vec<AiProfileCategory>,
        now: DateTime<Utc>,
    ) -> Result<PermissionGrant, String> {
        self.grant_with_options(app_id, app_name, scope, duration, allowed_profile_categories, None, None, now)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn grant_with_options(
        &mut self,
        app_id: Uuid,
        app_name: impl Into<String>,
        scope: ContextPermissionScope,
        duration: PermissionDuration,
        allowed_profile_categories: Vec<AiProfileCategory>,
        allowed_output_folder: Option<String>,
        inference_budget_micro_usd: Option<u64>,
        now: DateTime<Utc>,
    ) -> Result<PermissionGrant, String> {
        if scope.is_hard_blocked() {
            return Err(format!("{} is hard-blocked and can never be granted.", scope.title()));
        }
        let app_name = app_name.into();
        let (expires_at, remaining_uses) = match duration {
            PermissionDuration::Once => (Some(now + Duration::minutes(5)), Some(1)),
            PermissionDuration::OneHour => (Some(now + Duration::hours(1)), None),
            PermissionDuration::UntilRevoked => (None, None),
        };
        let cats = if scope == ContextPermissionScope::ReadAiProfile && allowed_profile_categories.is_empty() {
            AiProfileCategory::ALL.to_vec()
        } else {
            allowed_profile_categories
        };
        self.grants.retain(|g| !(g.app_id == app_id && g.scope == scope));
        let grant = PermissionGrant {
            id: Uuid::new_v4(),
            app_id,
            app_name: app_name.clone(),
            scope,
            duration,
            granted_at: now,
            expires_at,
            remaining_uses,
            allowed_profile_categories: cats,
            allowed_output_folder: allowed_output_folder.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()),
            inference_budget_micro_usd: inference_budget_micro_usd.filter(|&v| v > 0),
            inference_spent_micro_usd: 0,
        };
        self.grants.push(grant.clone());
        persist_json(&self.grants_path, &self.grants);
        self.record_audit(app_id, &app_name, scope, "allowed", &format!("Granted ({duration:?})"));
        Ok(grant)
    }

    fn active_held_micro_usd(&self, app_id: Uuid) -> u64 {
        self.active_budget_holds
            .values()
            .filter(|(aid, _)| *aid == app_id)
            .fold(0u64, |acc, (_, amt)| acc.saturating_add(*amt))
    }

    pub fn active_inference_budget_remaining_micro_usd(&self, app_id: Uuid, now: DateTime<Utc>) -> Option<u64> {
        let held = self.active_held_micro_usd(app_id);
        self.grants
            .iter()
            .filter(|g| {
                g.app_id == app_id
                    && !g.scope.is_hard_blocked()
                    && g.expires_at.is_none_or(|exp| now < exp)
                    && g.remaining_uses.is_none_or(|uses| uses > 0)
            })
            .filter_map(PermissionGrant::remaining_inference_budget_micro_usd)
            .map(|rem| rem.saturating_sub(held))
            .min()
    }

    /// Atomically reserves `max_micro_usd` against any active permission-grant inference budget
    /// for `app_id`, preventing concurrent requests from overrunning the cap.
    /// Returns `Ok(None)` when the app has no budget-capped permission grants.
    pub fn reserve_inference_budget(
        &mut self,
        app_id: Uuid,
        max_micro_usd: u64,
        now: DateTime<Utc>,
    ) -> Result<Option<Uuid>, String> {
        let Some(remaining) = self.active_inference_budget_remaining_micro_usd(app_id, now) else {
            return Ok(None);
        };
        if remaining == 0 || max_micro_usd > remaining {
            return Err("This request exceeds the remaining temporary permission inference budget.".into());
        }
        let hold_id = Uuid::new_v4();
        self.active_budget_holds.insert(hold_id, (app_id, max_micro_usd));
        Ok(Some(hold_id))
    }

    pub fn settle_inference_budget_hold(&mut self, hold_id: Uuid, actual_micro_usd: u64, now: DateTime<Utc>) {
        if let Some((app_id, _)) = self.active_budget_holds.remove(&hold_id) {
            self.record_inference_spend(app_id, actual_micro_usd, now);
        }
    }

    /// Fail-closed: charges the full reserved hold when upstream spend is ambiguous or unknown.
    pub fn charge_ambiguous_inference_budget_hold(&mut self, hold_id: Uuid, now: DateTime<Utc>) {
        if let Some((app_id, held_micro_usd)) = self.active_budget_holds.remove(&hold_id) {
            self.record_inference_spend(app_id, held_micro_usd, now);
        }
    }

    pub fn release_inference_budget_hold(&mut self, hold_id: Uuid) {
        self.active_budget_holds.remove(&hold_id);
    }

    pub fn record_inference_spend(&mut self, app_id: Uuid, micro_usd: u64, now: DateTime<Utc>) {
        if micro_usd == 0 { return; }
        let mut changed = false;
        for g in &mut self.grants {
            if g.app_id == app_id
                && !g.scope.is_hard_blocked()
                && g.expires_at.is_none_or(|exp| now < exp)
                && g.remaining_uses.is_none_or(|uses| uses > 0)
                && g.inference_budget_micro_usd.is_some()
            {
                g.inference_spent_micro_usd = g.inference_spent_micro_usd.saturating_add(micro_usd);
                changed = true;
            }
        }
        if changed { persist_json(&self.grants_path, &self.grants); }
    }

    pub fn revoke(&mut self, grant_id: Uuid) -> bool {
        let Some(pos) = self.grants.iter().position(|g| g.id == grant_id) else { return false };
        let removed = self.grants.remove(pos);
        persist_json(&self.grants_path, &self.grants);
        self.record_audit(removed.app_id, &removed.app_name, removed.scope, "revoked", "Grant revoked by user.");
        true
    }

    pub fn record_audit(&mut self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope, decision: &str, detail: &str) {
        self.audit.insert(0, PermissionAuditEntry {
            id: Uuid::new_v4(),
            timestamp: Utc::now(),
            app_id,
            app_name: app_name.into(),
            scope,
            decision: decision.into(),
            detail: detail.into(),
        });
        self.audit.truncate(MAX_PERMISSION_AUDIT_ENTRIES);
        persist_json(&self.audit_path, &self.audit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hard_blocks_financial_and_publish_and_consumes_once_grant() {
        let dir = tempfile::tempdir().unwrap();
        let mut center = PermissionCenter::open(dir.path());
        let (app_id, now) = (Uuid::new_v4(), Utc::now());
        assert!(matches!(center.check_and_consume(app_id, "Claude Code", ContextPermissionScope::ReadFinancialInfo, now), PermissionCheckOutcome::HardBlocked { .. }));
        assert!(center.grant(app_id, "Claude Code", ContextPermissionScope::ExternalPublication, PermissionDuration::OneHour, vec![], now).is_err());
        center.grant(app_id, "Claude Code", ContextPermissionScope::ReadMemory, PermissionDuration::Once, vec![], now).unwrap();
        assert!(matches!(center.check_and_consume(app_id, "Claude Code", ContextPermissionScope::ReadMemory, now), PermissionCheckOutcome::Allowed { .. }));
        assert_eq!(center.check_and_consume(app_id, "Claude Code", ContextPermissionScope::ReadMemory, now), PermissionCheckOutcome::NeedsPrompt);
    }

    #[test]
    fn atomic_budget_holds_ambiguous_charge_and_exhausted_grant_inactive() {
        let dir = tempfile::tempdir().unwrap();
        let mut center = PermissionCenter::open(dir.path());
        let (app_id, now) = (Uuid::new_v4(), Utc::now());
        center.grant_with_options(
            app_id, "Codex", ContextPermissionScope::ReadProjects, PermissionDuration::OneHour,
            vec![], None, Some(100_000), now,
        ).unwrap();

        let h1 = center.reserve_inference_budget(app_id, 60_000, now).unwrap().unwrap();
        assert_eq!(center.active_inference_budget_remaining_micro_usd(app_id, now), Some(40_000));
        // Concurrent second reservation exceeding remaining fails atomically
        assert!(center.reserve_inference_budget(app_id, 50_000, now).is_err());
        let h2 = center.reserve_inference_budget(app_id, 40_000, now).unwrap().unwrap();
        assert_eq!(center.active_inference_budget_remaining_micro_usd(app_id, now), Some(0));

        // Ambiguous charge deducts full hold h1; settle h2 deducts remaining 40k -> exhausted
        center.charge_ambiguous_inference_budget_hold(h1, now);
        center.settle_inference_budget_hold(h2, 40_000, now);
        assert_eq!(center.active_inference_budget_remaining_micro_usd(app_id, now), Some(0));
        assert!(center.list_active_grants(now).is_empty(), "exhausted budget grant must be inactive");
    }
}
