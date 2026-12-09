//! Personal Permission Center (`<data_dir>/permissions/{grants,audit}.json`, owner-only `0600`).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;

use crate::ai_profile::AiProfileCategory;
use crate::storage::{make_owner_only_dir, quarantine_corrupt_file, write_owner_only_atomically};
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
        self.is_retainable(now)
            && self.remaining_inference_budget_micro_usd().is_none_or(|rem| rem > 0)
    }

    /// True while a grant is neither hard-blocked, expired, nor out of discrete uses.
    /// Exhausted inference-budget grants remain retainable until expiry/revocation so
    /// budget enforcement stays fail-closed (`Some(0)`) instead of flipping to unlimited.
    pub(crate) fn is_retainable(&self, now: DateTime<Utc>) -> bool {
        !self.scope.is_hard_blocked()
            && self.expires_at.is_none_or(|exp| now < exp)
            && self.remaining_uses.is_none_or(|uses| uses > 0)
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

fn load_json_fail_closed<T: DeserializeOwned + Default>(path: &Path, label: &str) -> (T, Option<String>) {
    if !path.exists() {
        return (T::default(), None);
    }
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => return (T::default(), Some(format!("failed reading {label} ({}): {e}", path.display()))),
    };
    match serde_json::from_slice(&bytes) {
        Ok(val) => (val, None),
        Err(e) => {
            let quarantined = quarantine_corrupt_file(path, &bytes, label);
            let q_note = quarantined.as_ref().map(|p| format!(" (quarantined to {})", p.display())).unwrap_or_default();
            (T::default(), Some(format!("corrupt {label}: {e}{q_note}")))
        }
    }
}

fn persist_json<T: Serialize>(path: &Path, val: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        make_owner_only_dir(parent).map_err(|e| format!("create dir {}: {e}", parent.display()))?;
    }
    let bytes = serde_json::to_vec_pretty(val).map_err(|e| format!("serialize {}: {e}", path.display()))?;
    write_owner_only_atomically(path, &bytes).map_err(|e| format!("write {}: {e}", path.display()))
}

#[derive(Debug, Clone, Copy)]
struct BudgetHold {
    app_id: Uuid,
    grant_id: Uuid,
    max_micro_usd: u64,
}

pub struct PermissionCenter {
    grants_path: PathBuf,
    task_grants_path: PathBuf,
    audit_path: PathBuf,
    grants: Vec<PermissionGrant>,
    task_grants: Vec<TaskGrant>,
    audit: Vec<PermissionAuditEntry>,
    active_budget_holds: HashMap<Uuid, BudgetHold>,
    corrupt_grants_error: Option<String>,
    corrupt_task_grants_error: Option<String>,
    last_persistence_error: Option<String>,
}

impl PermissionCenter {
    pub fn open(data_dir: &Path) -> Self {
        let dir = data_dir.join("permissions");
        let (grants_path, task_grants_path, audit_path) = (dir.join("grants.json"), dir.join("task-grants.json"), dir.join("audit.json"));
        let (grants, corrupt_grants_error) = load_json_fail_closed(&grants_path, "permissions-grants");
        let (task_grants, corrupt_task_grants_error) = load_json_fail_closed(&task_grants_path, "permissions-task-grants");
        let (audit, audit_err) = load_json_fail_closed(&audit_path, "permissions-audit");
        if let Some(ref e) = corrupt_grants_error { eprintln!("PermissionCenter fail-closed: {e}"); }
        if let Some(ref e) = corrupt_task_grants_error { eprintln!("PermissionCenter fail-closed: {e}"); }
        if let Some(ref e) = audit_err { eprintln!("PermissionCenter audit warning: {e}"); }
        Self {
            grants_path, task_grants_path, audit_path, grants, task_grants, audit,
            active_budget_holds: HashMap::new(),
            corrupt_grants_error,
            corrupt_task_grants_error,
            last_persistence_error: None,
        }
    }

    pub fn is_corrupted(&self) -> bool { self.corrupt_grants_error.is_some() || self.corrupt_task_grants_error.is_some() }
    pub fn corrupt_grants_error(&self) -> Option<&str> { self.corrupt_grants_error.as_deref() }
    pub fn last_persistence_error(&self) -> Option<&str> { self.last_persistence_error.as_deref() }

    fn record_persist(&mut self, res: Result<(), String>) -> Result<(), String> {
        if let Err(ref e) = res {
            eprintln!("PermissionCenter persistence error: {e}");
            self.last_persistence_error = Some(e.clone());
        } else {
            self.last_persistence_error = None;
        }
        res
    }

    pub fn register_task_grant(&mut self, grant: TaskGrant) -> TaskGrant {
        self.task_grants.retain(|g| g.grant_id != grant.grant_id);
        self.task_grants.insert(0, grant.clone());
        let res = persist_json(&self.task_grants_path, &self.task_grants);
        let _ = self.record_persist(res);
        grant
    }

    pub fn list_task_grants(&self, now: DateTime<Utc>) -> Vec<TaskGrant> {
        if self.corrupt_task_grants_error.is_some() { return Vec::new(); }
        self.task_grants.iter().filter(|g| g.is_active(now)).cloned().collect()
    }

    pub fn revoke_task_grant(&mut self, grant_id: Uuid, now: DateTime<Utc>) -> bool {
        let Some(g) = self.task_grants.iter_mut().find(|g| g.grant_id == grant_id) else { return false };
        g.revoked_at = Some(now);
        let res = persist_json(&self.task_grants_path, &self.task_grants);
        let _ = self.record_persist(res);
        true
    }

    pub fn evaluate_task_grant(&self, grant_id: Uuid, req: &GrantEvaluationRequest, now: DateTime<Utc>) -> GrantDecision {
        if let Some(ref err) = self.corrupt_task_grants_error {
            return GrantDecision::Denied { code: "grant_store_corrupted".into(), reason: format!("Task grant store corrupted ({err}); failing closed.") };
        }
        match self.task_grants.iter().find(|g| g.grant_id == grant_id) {
            Some(g) => g.evaluate(req, now),
            None => GrantDecision::Denied { code: "grant_not_found".into(), reason: "No matching task grant found.".into() },
        }
    }

    pub fn list_active_grants(&mut self, now: DateTime<Utc>) -> Vec<PermissionGrant> {
        if self.corrupt_grants_error.is_some() { return Vec::new(); }
        let before = self.grants.len();
        self.grants.retain(|g| g.is_retainable(now));
        if self.grants.len() != before {
            let res = persist_json(&self.grants_path, &self.grants);
            let _ = self.record_persist(res);
        }
        self.grants.iter().filter(|g| g.is_active(now)).cloned().collect()
    }

    pub fn list_audit(&self) -> Vec<PermissionAuditEntry> {
        let mut out = self.audit.clone();
        out.sort_by_key(|a| std::cmp::Reverse(a.timestamp));
        out
    }

    pub fn check_and_consume(&mut self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope, now: DateTime<Utc>) -> PermissionCheckOutcome {
        if let Some(ref err) = self.corrupt_grants_error {
            let reason = format!("Permission grant store is corrupted ({err}); failing closed.");
            return PermissionCheckOutcome::HardBlocked { reason };
        }
        if scope.is_hard_blocked() {
            let reason = format!("{} is permanently hard-blocked by Cloak's Personal Permission Center.", scope.title());
            self.record_audit(app_id, app_name, scope, "hard_blocked", &reason);
            return PermissionCheckOutcome::HardBlocked { reason };
        }
        let before = self.grants.len();
        self.grants.retain(|g| g.is_retainable(now));
        if self.grants.len() != before {
            let res = persist_json(&self.grants_path, &self.grants);
            let _ = self.record_persist(res);
        }
        if let Some(pos) = self.grants.iter().position(|g| g.app_id == app_id && g.scope == scope && g.is_active(now)) {
            let grant = self.grants[pos].clone();
            if let Some(rem) = self.grants[pos].remaining_uses {
                if rem <= 1 {
                    let removed = self.grants.remove(pos);
                    self.active_budget_holds.retain(|_, h| h.grant_id != removed.id);
                } else {
                    self.grants[pos].remaining_uses = Some(rem - 1);
                }
                let res = persist_json(&self.grants_path, &self.grants);
                let _ = self.record_persist(res);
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
        if let Some(ref err) = self.corrupt_grants_error {
            return Err(format!("Permission grant store is corrupted ({err}); failing closed."));
        }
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
        let prev_grants = self.grants.clone();
        let replaced_ids: Vec<Uuid> = self.grants.iter()
            .filter(|g| g.app_id == app_id && g.scope == scope)
            .map(|g| g.id)
            .collect();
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
        let persist_res = persist_json(&self.grants_path, &self.grants);
        if let Err(err) = self.record_persist(persist_res) {
            self.grants = prev_grants;
            return Err(format!("Failed to persist permission grant: {err}"));
        }
        if !replaced_ids.is_empty() {
            self.active_budget_holds.retain(|_, h| !replaced_ids.contains(&h.grant_id));
        }
        self.record_audit(app_id, &app_name, scope, "allowed", &format!("Granted ({duration:?})"));
        Ok(grant)
    }

    fn active_held_for_grant(&self, grant_id: Uuid) -> u64 {
        self.active_budget_holds
            .values()
            .filter(|h| h.grant_id == grant_id)
            .fold(0u64, |acc, h| acc.saturating_add(h.max_micro_usd))
    }

    fn constraining_budget_grant(&self, app_id: Uuid, now: DateTime<Utc>) -> Option<(Uuid, u64)> {
        self.grants
            .iter()
            .filter(|g| g.app_id == app_id && g.is_retainable(now))
            .filter_map(|g| {
                let rem = g.remaining_inference_budget_micro_usd()?;
                Some((g.id, rem.saturating_sub(self.active_held_for_grant(g.id))))
            })
            .min_by_key(|&(_, rem)| rem)
    }

    pub fn active_inference_budget_remaining_micro_usd(&self, app_id: Uuid, now: DateTime<Utc>) -> Option<u64> {
        if self.corrupt_grants_error.is_some() {
            return Some(0);
        }
        self.constraining_budget_grant(app_id, now).map(|(_, rem)| rem)
    }

    /// Atomically reserves `max_micro_usd` against the most constraining active permission-grant
    /// inference budget for `app_id`, preventing concurrent requests from overrunning the cap.
    /// Returns `Ok(None)` when the app has no budget-capped permission grants.
    pub fn reserve_inference_budget(
        &mut self,
        app_id: Uuid,
        max_micro_usd: u64,
        now: DateTime<Utc>,
    ) -> Result<Option<Uuid>, String> {
        if let Some(ref err) = self.corrupt_grants_error {
            return Err(format!("Permission grant store is corrupted ({err}); failing closed."));
        }
        let Some((grant_id, remaining)) = self.constraining_budget_grant(app_id, now) else {
            return Ok(None);
        };
        if remaining == 0 || max_micro_usd > remaining {
            return Err("This request exceeds the remaining temporary permission inference budget.".into());
        }
        let hold_id = Uuid::new_v4();
        self.active_budget_holds.insert(hold_id, BudgetHold { app_id, grant_id, max_micro_usd });
        Ok(Some(hold_id))
    }

    fn record_inference_spend_for_grant(&mut self, grant_id: Uuid, app_id: Uuid, micro_usd: u64, now: DateTime<Utc>) {
        if micro_usd == 0 { return; }
        if let Some(g) = self.grants.iter_mut().find(|g| g.id == grant_id && g.inference_budget_micro_usd.is_some()) {
            g.inference_spent_micro_usd = g.inference_spent_micro_usd.saturating_add(micro_usd);
            let res = persist_json(&self.grants_path, &self.grants);
            let _ = self.record_persist(res);
            return;
        }
        // Fallback if the original grant was replaced while a hold was in flight.
        self.record_inference_spend(app_id, micro_usd, now);
    }

    pub fn settle_inference_budget_hold(&mut self, hold_id: Uuid, actual_micro_usd: u64, now: DateTime<Utc>) {
        if let Some(hold) = self.active_budget_holds.remove(&hold_id) {
            self.record_inference_spend_for_grant(hold.grant_id, hold.app_id, actual_micro_usd, now);
        }
    }

    /// Fail-closed: charges the full reserved hold when upstream spend is ambiguous or unknown.
    pub fn charge_ambiguous_inference_budget_hold(&mut self, hold_id: Uuid, now: DateTime<Utc>) {
        if let Some(hold) = self.active_budget_holds.remove(&hold_id) {
            self.record_inference_spend_for_grant(hold.grant_id, hold.app_id, hold.max_micro_usd, now);
        }
    }

    pub fn release_inference_budget_hold(&mut self, hold_id: Uuid) {
        self.active_budget_holds.remove(&hold_id);
    }

    pub fn record_inference_spend(&mut self, app_id: Uuid, micro_usd: u64, now: DateTime<Utc>) {
        if micro_usd == 0 { return; }
        let target_id = self.constraining_budget_grant(app_id, now).map(|(id, _)| id);
        if let Some(gid) = target_id
            && let Some(g) = self.grants.iter_mut().find(|g| g.id == gid)
        {
            g.inference_spent_micro_usd = g.inference_spent_micro_usd.saturating_add(micro_usd);
            let res = persist_json(&self.grants_path, &self.grants);
            let _ = self.record_persist(res);
        }
    }

    pub fn revoke(&mut self, grant_id: Uuid) -> bool {
        let Some(pos) = self.grants.iter().position(|g| g.id == grant_id) else { return false };
        let removed = self.grants.remove(pos);
        self.active_budget_holds.retain(|_, h| h.grant_id != grant_id);
        let res = persist_json(&self.grants_path, &self.grants);
        let _ = self.record_persist(res);
        self.record_audit(removed.app_id, &removed.app_name, removed.scope, "revoked", "Grant revoked by user.");
        true
    }

    pub fn revoke_all(&mut self) {
        self.grants.clear();
        self.active_budget_holds.clear();
        let res = persist_json(&self.grants_path, &self.grants);
        let _ = self.record_persist(res);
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
        let res = persist_json(&self.audit_path, &self.audit);
        let _ = self.record_persist(res);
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
        // P0: exhausted grant MUST NOT be pruned fail-open to unlimited spend after list_active_grants / check_and_consume!
        assert_eq!(center.check_and_consume(app_id, "Codex", ContextPermissionScope::ReadProjects, now), PermissionCheckOutcome::NeedsPrompt);
        assert_eq!(center.active_inference_budget_remaining_micro_usd(app_id, now), Some(0));
        assert!(center.reserve_inference_budget(app_id, 1, now).is_err());
    }

    #[test]
    fn p0_corrupt_grants_quarantined_fail_closed_and_per_grant_holds_never_double_charge() {
        let dir = tempfile::tempdir().unwrap();
        let perms_dir = dir.path().join("permissions");
        fs::create_dir_all(&perms_dir).unwrap();
        fs::write(perms_dir.join("grants.json"), b"{corrupt-json").unwrap();
        let mut corrupt_center = PermissionCenter::open(dir.path());
        let (app_id, now) = (Uuid::new_v4(), Utc::now());
        assert!(corrupt_center.is_corrupted());
        assert!(matches!(corrupt_center.check_and_consume(app_id, "App", ContextPermissionScope::ReadProjects, now), PermissionCheckOutcome::HardBlocked { .. }));
        assert_eq!(corrupt_center.active_inference_budget_remaining_micro_usd(app_id, now), Some(0));
        assert!(corrupt_center.reserve_inference_budget(app_id, 1, now).is_err());
        assert!(corrupt_center.grant(app_id, "App", ContextPermissionScope::ReadProjects, PermissionDuration::OneHour, vec![], now).is_err());

        // Per-grant hold settles only against its specific grant (no double-charging across two grants for the same app).
        let dir2 = tempfile::tempdir().unwrap();
        let mut center = PermissionCenter::open(dir2.path());
        let g1 = center.grant_with_options(app_id, "App", ContextPermissionScope::ReadProjects, PermissionDuration::OneHour, vec![], None, Some(50_000), now).unwrap();
        let g2 = center.grant_with_options(app_id, "App", ContextPermissionScope::ReadMemory, PermissionDuration::OneHour, vec![], None, Some(100_000), now).unwrap();
        let hold = center.reserve_inference_budget(app_id, 30_000, now).unwrap().unwrap();
        center.settle_inference_budget_hold(hold, 30_000, now);
        let active = center.list_active_grants(now);
        let g1_now = active.iter().find(|g| g.id == g1.id).unwrap();
        let g2_now = active.iter().find(|g| g.id == g2.id).unwrap();
        assert_eq!((g1_now.inference_spent_micro_usd, g2_now.inference_spent_micro_usd), (30_000, 0));

        // Revoking a grant clears its in-flight holds.
        let h2 = center.reserve_inference_budget(app_id, 10_000, now).unwrap().unwrap();
        assert!(center.revoke(g1.id));
        center.settle_inference_budget_hold(h2, 10_000, now);
        assert_eq!(center.active_inference_budget_remaining_micro_usd(app_id, now), Some(100_000));
    }
}
