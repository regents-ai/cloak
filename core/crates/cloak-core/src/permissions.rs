//! Personal Permission Center (`<data_dir>/permissions/{grants,audit}.json`, owner-only `0600`).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;

use crate::ai_profile::AiProfileCategory;
use crate::storage::{self, make_owner_only_dir, write_owner_only_atomically};
use crate::task_grant::{GrantDecision, GrantEvaluationRequest, TaskGrant};

const MAX_PERMISSION_AUDIT_ENTRIES: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextPermissionScope { ReadLibraryFiles, ReadAiProfile, ReadMemory, ReadProjects, WriteDrafts, ReadFinancialInfo, ExternalPublication }

impl ContextPermissionScope {
    pub const ALL: [Self; 7] = [Self::ReadLibraryFiles, Self::ReadAiProfile, Self::ReadMemory, Self::ReadProjects, Self::WriteDrafts, Self::ReadFinancialInfo, Self::ExternalPublication];
    pub const fn is_hard_blocked(self) -> bool { matches!(self, Self::ReadFinancialInfo | Self::ExternalPublication) }
    pub const fn title(self) -> &'static str {
        match self {
            Self::ReadLibraryFiles => "Read approved library files", Self::ReadAiProfile => "Read Portable AI Profile",
            Self::ReadMemory => "Read local memory", Self::ReadProjects => "Read saved projects",
            Self::WriteDrafts => "Write drafts to approved output", Self::ReadFinancialInfo => "Read financial & wallet info",
            Self::ExternalPublication => "Publish or post externally",
        }
    }
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadLibraryFiles => "read_library_files", Self::ReadAiProfile => "read_ai_profile", Self::ReadMemory => "read_memory",
            Self::ReadProjects => "read_projects", Self::WriteDrafts => "write_drafts", Self::ReadFinancialInfo => "read_financial_info", Self::ExternalPublication => "external_publication",
        }
    }
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "read_library_files" | "library" => Some(Self::ReadLibraryFiles), "read_ai_profile" | "profile" => Some(Self::ReadAiProfile),
            "read_memory" | "memory" => Some(Self::ReadMemory), "read_projects" | "projects" => Some(Self::ReadProjects),
            "write_drafts" | "drafts" => Some(Self::WriteDrafts), "read_financial_info" | "financial" => Some(Self::ReadFinancialInfo),
            "external_publication" | "publish" => Some(Self::ExternalPublication), _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionDuration { Once, OneHour, UntilRevoked }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionGrant {
    pub id: Uuid, pub app_id: Uuid, pub app_name: String, pub scope: ContextPermissionScope, pub duration: PermissionDuration,
    pub granted_at: DateTime<Utc>, pub expires_at: Option<DateTime<Utc>>, pub remaining_uses: Option<u32>,
    #[serde(default)] pub allowed_profile_categories: Vec<AiProfileCategory>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub allowed_output_folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub inference_budget_micro_usd: Option<u64>,
    #[serde(default)] pub inference_spent_micro_usd: u64,
}

impl PermissionGrant {
    pub fn remaining_inference_budget_micro_usd(&self) -> Option<u64> {
        self.inference_budget_micro_usd.map(|cap| cap.saturating_sub(self.inference_spent_micro_usd))
    }

    /// Retained on disk while time/uses are still valid — even if inference budget is exhausted (CRS-10).
    pub fn is_retained(&self, now: DateTime<Utc>) -> bool {
        !self.scope.is_hard_blocked()
            && self.expires_at.is_none_or(|exp| now < exp)
            && self.remaining_uses.is_none_or(|uses| uses > 0)
    }

    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        self.is_retained(now) && self.remaining_inference_budget_micro_usd().is_none_or(|rem| rem > 0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionAuditEntry { pub id: Uuid, pub timestamp: DateTime<Utc>, pub app_id: Uuid, pub app_name: String, pub scope: ContextPermissionScope, pub decision: String, pub detail: String }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionCheckOutcome { Allowed { grant: PermissionGrant }, HardBlocked { reason: String }, NeedsPrompt }

fn load_json_fail_closed<T: DeserializeOwned + Default>(path: &Path, stem: &str) -> (T, bool) {
    match fs::read(path) {
        Ok(b) => match serde_json::from_slice(&b) {
            Ok(v) => (v, false),
            Err(_) => { let _ = storage::quarantine_corrupt_file(path, &b, stem); (T::default(), true) }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (T::default(), false),
        Err(_) => (T::default(), true),
    }
}

fn persist_json<T: Serialize>(path: &Path, val: &T) {
    if let Some(parent) = path.parent() { let _ = make_owner_only_dir(parent); }
    if let Ok(bytes) = serde_json::to_vec_pretty(val) { let _ = write_owner_only_atomically(path, &bytes); }
}

pub struct PermissionCenter {
    grants_path: PathBuf,
    task_grants_path: PathBuf,
    audit_path: PathBuf,
    grants: Vec<PermissionGrant>,
    task_grants: Vec<TaskGrant>,
    audit: Vec<PermissionAuditEntry>,
    grants_stamp: Option<(std::time::SystemTime, u64)>,
    task_grants_stamp: Option<(std::time::SystemTime, u64)>,
    audit_stamp: Option<(std::time::SystemTime, u64)>,
    grants_corrupted: bool,
    active_budget_holds: HashMap<Uuid, (Uuid, u64)>,
}

impl PermissionCenter {
    pub fn open(data_dir: &Path) -> Self {
        let dir = data_dir.join("permissions");
        let (grants_path, task_grants_path, audit_path) = (dir.join("grants.json"), dir.join("task-grants.json"), dir.join("audit.json"));
        let (grants, grants_corrupted) = load_json_fail_closed(&grants_path, "permission-grants");
        let (task_grants, _) = load_json_fail_closed(&task_grants_path, "task-grants");
        let (audit, _) = load_json_fail_closed(&audit_path, "permission-audit");
        Self {
            grants_stamp: storage::file_stamp(&grants_path), task_grants_stamp: storage::file_stamp(&task_grants_path), audit_stamp: storage::file_stamp(&audit_path),
            grants_path, task_grants_path, audit_path, grants, task_grants, audit, grants_corrupted, active_budget_holds: HashMap::new(),
        }
    }

    pub fn is_grants_corrupted(&self) -> bool { self.grants_corrupted }

    fn sync_grants(&mut self) {
        let cur = storage::file_stamp(&self.grants_path);
        if cur != self.grants_stamp {
            let (g, corrupt) = load_json_fail_closed(&self.grants_path, "permission-grants");
            self.grants = g; self.grants_corrupted = corrupt; self.grants_stamp = cur;
        }
    }
    fn sync_task_grants(&mut self) {
        let cur = storage::file_stamp(&self.task_grants_path);
        if cur != self.task_grants_stamp { self.task_grants = load_json_fail_closed(&self.task_grants_path, "task-grants").0; self.task_grants_stamp = cur; }
    }
    fn save_grants(&mut self) {
        if self.grants_corrupted { return; }
        persist_json(&self.grants_path, &self.grants);
        self.grants_stamp = storage::file_stamp(&self.grants_path);
    }
    fn save_task_grants(&mut self) {
        persist_json(&self.task_grants_path, &self.task_grants);
        self.task_grants_stamp = storage::file_stamp(&self.task_grants_path);
    }
    fn with_grants_lock<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let p = self.grants_path.clone();
        let mut slot = Some(f);
        storage::with_file_lock::<R, std::io::Error>(&p, || { self.sync_grants(); Ok((slot.take().unwrap())(self)) })
            .unwrap_or_else(|_| { self.sync_grants(); (slot.take().unwrap())(self) })
    }

    pub fn register_task_grant(&mut self, grant: TaskGrant) -> TaskGrant {
        let p = self.task_grants_path.clone();
        let g = grant.clone();
        let _ = storage::with_file_lock::<(), std::io::Error>(&p, || {
            self.sync_task_grants();
            self.task_grants.retain(|x| x.grant_id != g.grant_id);
            self.task_grants.insert(0, g.clone());
            self.save_task_grants();
            Ok(())
        });
        grant
    }

    pub fn list_task_grants(&self, now: DateTime<Utc>) -> Vec<TaskGrant> {
        let list = if storage::file_stamp(&self.task_grants_path) != self.task_grants_stamp {
            load_json_fail_closed::<Vec<TaskGrant>>(&self.task_grants_path, "task-grants").0
        } else { self.task_grants.clone() };
        list.into_iter().filter(|g| g.is_active(now)).collect()
    }

    pub fn revoke_task_grant(&mut self, grant_id: Uuid, now: DateTime<Utc>) -> bool {
        let p = self.task_grants_path.clone();
        storage::with_file_lock::<bool, std::io::Error>(&p, || {
            self.sync_task_grants();
            let Some(g) = self.task_grants.iter_mut().find(|g| g.grant_id == grant_id) else { return Ok(false) };
            g.revoked_at = Some(now);
            self.save_task_grants();
            Ok(true)
        }).unwrap_or(false)
    }

    pub fn evaluate_task_grant(&self, grant_id: Uuid, req: &GrantEvaluationRequest, now: DateTime<Utc>) -> GrantDecision {
        let list = if storage::file_stamp(&self.task_grants_path) != self.task_grants_stamp {
            load_json_fail_closed::<Vec<TaskGrant>>(&self.task_grants_path, "task-grants").0
        } else { self.task_grants.clone() };
        match list.iter().find(|g| g.grant_id == grant_id) {
            Some(g) => g.evaluate(req, now),
            None => GrantDecision::Denied { code: "grant_not_found".into(), reason: "No matching task grant found.".into() },
        }
    }

    pub fn list_active_grants(&mut self, now: DateTime<Utc>) -> Vec<PermissionGrant> {
        self.with_grants_lock(|s| {
            let before = s.grants.len();
            // CRS-10: Keep exhausted-budget grants retained until expiry so zero remaining budget stays enforced.
            s.grants.retain(|g| g.is_retained(now));
            if s.grants.len() != before { s.save_grants(); }
            s.grants.iter().filter(|g| g.is_active(now)).cloned().collect()
        })
    }

    pub fn list_audit(&self) -> Vec<PermissionAuditEntry> {
        let mut out = if storage::file_stamp(&self.audit_path) != self.audit_stamp {
            load_json_fail_closed::<Vec<PermissionAuditEntry>>(&self.audit_path, "permission-audit").0
        } else { self.audit.clone() };
        out.sort_by_key(|a| std::cmp::Reverse(a.timestamp));
        out
    }

    pub fn check_and_consume(&mut self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope, now: DateTime<Utc>) -> PermissionCheckOutcome {
        if scope.is_hard_blocked() {
            let reason = format!("{} is permanently hard-blocked by Cloak's Personal Permission Center.", scope.title());
            self.record_audit(app_id, app_name, scope, "hard_blocked", &reason);
            return PermissionCheckOutcome::HardBlocked { reason };
        }
        let outcome = self.with_grants_lock(|s| {
            s.grants.retain(|g| g.is_retained(now));
            if let Some(pos) = s.grants.iter().position(|g| g.app_id == app_id && g.scope == scope && g.is_active(now)) {
                let grant = s.grants[pos].clone();
                if let Some(rem) = s.grants[pos].remaining_uses {
                    if rem <= 1 { s.grants.remove(pos); } else { s.grants[pos].remaining_uses = Some(rem - 1); }
                    s.save_grants();
                }
                return Some(grant);
            }
            None
        });
        if let Some(grant) = outcome {
            self.record_audit(app_id, app_name, scope, "allowed", "Active permission grant matched.");
            return PermissionCheckOutcome::Allowed { grant };
        }
        PermissionCheckOutcome::NeedsPrompt
    }

    pub fn grant(&mut self, app_id: Uuid, app_name: impl Into<String>, scope: ContextPermissionScope, duration: PermissionDuration, allowed_profile_categories: Vec<AiProfileCategory>, now: DateTime<Utc>) -> Result<PermissionGrant, String> {
        self.grant_with_options(app_id, app_name, scope, duration, allowed_profile_categories, None, None, now)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn grant_with_options(&mut self, app_id: Uuid, app_name: impl Into<String>, scope: ContextPermissionScope, duration: PermissionDuration, allowed_profile_categories: Vec<AiProfileCategory>, allowed_output_folder: Option<String>, inference_budget_micro_usd: Option<u64>, now: DateTime<Utc>) -> Result<PermissionGrant, String> {
        if scope.is_hard_blocked() { return Err(format!("{} is hard-blocked and can never be granted.", scope.title())); }
        let app_name = app_name.into();
        let (expires_at, remaining_uses) = match duration {
            PermissionDuration::Once => (Some(now + Duration::minutes(5)), Some(1)),
            PermissionDuration::OneHour => (Some(now + Duration::hours(1)), None),
            PermissionDuration::UntilRevoked => (None, None),
        };
        let cats = if scope == ContextPermissionScope::ReadAiProfile && allowed_profile_categories.is_empty() { AiProfileCategory::ALL.to_vec() } else { allowed_profile_categories };
        let grant = PermissionGrant {
            id: Uuid::new_v4(), app_id, app_name: app_name.clone(), scope, duration, granted_at: now, expires_at, remaining_uses,
            allowed_profile_categories: cats, allowed_output_folder: allowed_output_folder.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()),
            inference_budget_micro_usd: inference_budget_micro_usd.filter(|&v| v > 0), inference_spent_micro_usd: 0,
        };
        self.with_grants_lock(|s| { s.grants.retain(|g| !(g.app_id == app_id && g.scope == scope)); s.grants.push(grant.clone()); s.save_grants(); });
        self.record_audit(app_id, &app_name, scope, "allowed", &format!("Granted ({duration:?})"));
        Ok(grant)
    }

    fn active_held_micro_usd(&self, app_id: Uuid) -> u64 {
        self.active_budget_holds.values().filter(|(aid, _)| *aid == app_id).fold(0u64, |acc, (_, amt)| acc.saturating_add(*amt))
    }

    pub fn active_inference_budget_remaining_micro_usd(&self, app_id: Uuid, now: DateTime<Utc>) -> Option<u64> {
        let held = self.active_held_micro_usd(app_id);
        let grants = if storage::file_stamp(&self.grants_path) != self.grants_stamp {
            load_json_fail_closed::<Vec<PermissionGrant>>(&self.grants_path, "permission-grants").0
        } else { self.grants.clone() };
        grants.iter().filter(|g| g.app_id == app_id && g.is_retained(now))
            .filter_map(PermissionGrant::remaining_inference_budget_micro_usd)
            .map(|rem| rem.saturating_sub(held)).min()
    }

    pub fn reserve_inference_budget(&mut self, app_id: Uuid, max_micro_usd: u64, now: DateTime<Utc>) -> Result<Option<Uuid>, String> {
        self.sync_grants();
        let Some(remaining) = self.active_inference_budget_remaining_micro_usd(app_id, now) else { return Ok(None); };
        if remaining == 0 || max_micro_usd > remaining {
            return Err("This request exceeds the remaining temporary permission inference budget.".into());
        }
        let hold_id = Uuid::new_v4();
        self.active_budget_holds.insert(hold_id, (app_id, max_micro_usd));
        Ok(Some(hold_id))
    }

    pub fn settle_inference_budget_hold(&mut self, hold_id: Uuid, actual_micro_usd: u64, now: DateTime<Utc>) {
        if let Some((app_id, _)) = self.active_budget_holds.remove(&hold_id) { self.record_inference_spend(app_id, actual_micro_usd, now); }
    }

    pub fn charge_ambiguous_inference_budget_hold(&mut self, hold_id: Uuid, now: DateTime<Utc>) {
        if let Some((app_id, held_micro_usd)) = self.active_budget_holds.remove(&hold_id) { self.record_inference_spend(app_id, held_micro_usd, now); }
    }

    pub fn release_inference_budget_hold(&mut self, hold_id: Uuid) { self.active_budget_holds.remove(&hold_id); }

    pub fn record_inference_spend(&mut self, app_id: Uuid, micro_usd: u64, now: DateTime<Utc>) {
        if micro_usd == 0 { return; }
        self.with_grants_lock(|s| {
            let mut changed = false;
            for g in &mut s.grants {
                if g.app_id == app_id && g.is_retained(now) && g.inference_budget_micro_usd.is_some() {
                    g.inference_spent_micro_usd = g.inference_spent_micro_usd.saturating_add(micro_usd);
                    changed = true;
                }
            }
            if changed { s.save_grants(); }
        });
    }

    pub fn revoke(&mut self, grant_id: Uuid) -> bool {
        let removed = self.with_grants_lock(|s| {
            let pos = s.grants.iter().position(|g| g.id == grant_id)?;
            let r = s.grants.remove(pos);
            s.save_grants();
            Some(r)
        });
        let Some(removed) = removed else { return false };
        self.record_audit(removed.app_id, &removed.app_name, removed.scope, "revoked", "Grant revoked by user.");
        true
    }

    pub fn record_audit(&mut self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope, decision: &str, detail: &str) {
        let p = self.audit_path.clone();
        let entry = PermissionAuditEntry { id: Uuid::new_v4(), timestamp: Utc::now(), app_id, app_name: app_name.into(), scope, decision: decision.into(), detail: detail.into() };
        let _ = storage::with_file_lock::<(), std::io::Error>(&p, || {
            if storage::file_stamp(&p) != self.audit_stamp { self.audit = load_json_fail_closed(&p, "permission-audit").0; }
            self.audit.insert(0, entry);
            self.audit.truncate(MAX_PERMISSION_AUDIT_ENTRIES);
            persist_json(&p, &self.audit);
            self.audit_stamp = storage::file_stamp(&p);
            Ok(())
        });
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
        // CRS-10: Exhausted budget cap MUST stay enforced (Some(0), NOT None!) even after list_active_grants().
        assert_eq!(center.active_inference_budget_remaining_micro_usd(app_id, now), Some(0));
        assert!(center.reserve_inference_budget(app_id, 1, now).is_err());
        // CR2-N1: External CLI revoke takes effect immediately in running PermissionCenter.
        let g = center.grant(app_id, "Codex", ContextPermissionScope::ReadMemory, PermissionDuration::OneHour, vec![], now).unwrap();
        assert!(PermissionCenter::open(dir.path()).revoke(g.id));
        assert_eq!(center.check_and_consume(app_id, "Codex", ContextPermissionScope::ReadMemory, now), PermissionCheckOutcome::NeedsPrompt);
    }
}
