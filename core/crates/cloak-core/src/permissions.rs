//! Personal Permission Center (`<data_dir>/permissions/{grants,audit}.json`, owner-only `0600`).

use std::collections::HashMap;
use std::path::Path;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ai_profile::AiProfileCategory;
use crate::storage::{self, SyncedJsonStore};

const MAX_PERMISSION_AUDIT_ENTRIES: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextPermissionScope {
    ReadLibraryFiles,
    ReadAiProfile,
    ReadMemory,
    ReadProjects,
    DelegateLocal,
    DelegateCloud,
    WriteDrafts,
    DraftStarfishTx,
    CheckTacitPay,
    DraftTacitPay,
    ReadFinancialInfo,
    ExternalPublication,
    ModifySecurityPosture,
}

impl ContextPermissionScope {
    pub const ALL: [Self; 13] = [
        Self::ReadLibraryFiles,
        Self::ReadAiProfile,
        Self::ReadMemory,
        Self::ReadProjects,
        Self::DelegateLocal,
        Self::DelegateCloud,
        Self::WriteDrafts,
        Self::DraftStarfishTx,
        Self::CheckTacitPay,
        Self::DraftTacitPay,
        Self::ReadFinancialInfo,
        Self::ExternalPublication,
        Self::ModifySecurityPosture,
    ];
    pub const fn is_hard_blocked(self) -> bool {
        matches!(self, Self::ReadFinancialInfo | Self::ExternalPublication | Self::ModifySecurityPosture)
    }
    pub const fn title(self) -> &'static str {
        match self {
            Self::ReadLibraryFiles => "Read approved library files", Self::ReadAiProfile => "Read Portable AI Profile",
            Self::ReadMemory => "Read local memory", Self::ReadProjects => "Read saved projects",
            Self::DelegateLocal => "Run tasks on this device",
            Self::DelegateCloud => "Send tasks to cloud models",
            Self::DraftStarfishTx => "Save Starfish proposals to Private Inbox",
            Self::CheckTacitPay => "Check supplied Tacit Pay details offline",
            Self::DraftTacitPay => "Save Tacit Pay reviews to Private Inbox",
            Self::WriteDrafts => "Write drafts to approved output", Self::ReadFinancialInfo => "Read financial & wallet info",
            Self::ExternalPublication => "Publish or post externally",
            Self::ModifySecurityPosture => "Modify security posture or policy",
        }
    }
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadLibraryFiles => "read_library_files", Self::ReadAiProfile => "read_ai_profile", Self::ReadMemory => "read_memory",
            Self::ReadProjects => "read_projects", Self::WriteDrafts => "write_drafts",
            Self::DelegateLocal => "delegate_local", Self::DelegateCloud => "delegate_cloud",
            Self::DraftStarfishTx => "draft_starfish_tx",
            Self::CheckTacitPay => "check_tacit_pay", Self::DraftTacitPay => "draft_tacit_pay",
            Self::ReadFinancialInfo => "read_financial_info", Self::ExternalPublication => "external_publication",
            Self::ModifySecurityPosture => "modify_security_posture",
        }
    }
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "read_library_files" | "library" => Some(Self::ReadLibraryFiles), "read_ai_profile" | "profile" => Some(Self::ReadAiProfile),
            "read_memory" | "memory" => Some(Self::ReadMemory), "read_projects" | "projects" => Some(Self::ReadProjects),
            "delegate_local" => Some(Self::DelegateLocal),
            "delegate_cloud" => Some(Self::DelegateCloud),
            "draft_starfish_tx" => Some(Self::DraftStarfishTx),
            "check_tacit_pay" => Some(Self::CheckTacitPay),
            "draft_tacit_pay" => Some(Self::DraftTacitPay),
            "write_drafts" | "drafts" => Some(Self::WriteDrafts), "read_financial_info" | "financial" => Some(Self::ReadFinancialInfo),
            "external_publication" | "publish" => Some(Self::ExternalPublication),
            "modify_security_posture" | "posture" => Some(Self::ModifySecurityPosture),
            _ => None,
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

#[derive(Debug, Clone, Copy)]
struct BudgetHold {
    app_id: Uuid,
    grant_id: Uuid,
    max_micro_usd: u64,
}

pub struct PermissionCenter {
    grants: SyncedJsonStore<Vec<PermissionGrant>>,
    audit: SyncedJsonStore<Vec<PermissionAuditEntry>>,
    active_budget_holds: HashMap<Uuid, BudgetHold>,
    last_persistence_error: Option<String>,
}

impl PermissionCenter {
    pub fn open(data_dir: &Path) -> Self {
        let dir = data_dir.join("permissions");
        let grants = SyncedJsonStore::open(dir.join("grants.json"), "permission-grants", "permission-grants");
        let audit = SyncedJsonStore::open(dir.join("audit.json"), "permission-audit", "permission-audit");
        if let Some(e) = grants.corrupt_reason() { eprintln!("PermissionCenter fail-closed: {e}"); }
        if let Some(e) = audit.corrupt_reason() { eprintln!("PermissionCenter audit warning: {e}"); }
        Self { grants, audit, active_budget_holds: HashMap::new(), last_persistence_error: None }
    }

    pub fn is_corrupted(&self) -> bool { self.grants.is_corrupted() }
    pub fn is_grants_corrupted(&self) -> bool { self.grants.is_corrupted() }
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

    fn save_grants(&mut self) -> Result<(), String> {
        let res = self.grants.save_checked("Permission grant store", true);
        self.record_persist(res)
    }

    fn with_grants_lock<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let p = self.grants.path.clone();
        let mut slot = Some(f);
        storage::with_file_lock::<R, std::io::Error>(&p, || { self.grants.sync(); Ok((slot.take().unwrap())(self)) })
            .unwrap_or_else(|_| { self.grants.sync(); (slot.take().unwrap())(self) })
    }

    /// Inspect only this caller's scopes. Discovery must never use up a one-time grant.
    pub fn granted_scopes(&self, app_id: Uuid, now: DateTime<Utc>) -> Option<Vec<ContextPermissionScope>> {
        let (grants, error) = self.grants.snapshot();
        error.is_none().then(|| grants.into_iter()
            .filter(|g| g.app_id == app_id && g.is_active(now))
            .map(|g| g.scope).collect())
    }

    pub fn list_active_grants(&mut self, now: DateTime<Utc>) -> Vec<PermissionGrant> {
        self.with_grants_lock(|s| {
            if s.grants.corrupt_error.is_some() { return Vec::new(); }
            let before = s.grants.data.len();
            // CRS-10: Keep exhausted-budget grants retained until expiry so zero remaining budget stays enforced.
            s.grants.data.retain(|g| g.is_retained(now));
            if s.grants.data.len() != before { let _ = s.save_grants(); }
            s.grants.data.iter().filter(|g| g.is_active(now)).cloned().collect()
        })
    }

    pub fn list_audit(&self) -> Vec<PermissionAuditEntry> {
        let mut out = self.audit.snapshot().0;
        out.sort_by_key(|a| std::cmp::Reverse(a.timestamp));
        out
    }

    pub fn check_and_consume(&mut self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope, now: DateTime<Utc>) -> PermissionCheckOutcome {
        if let Some(reason) = self.grants.corrupt_msg("Permission grant store") {
            return PermissionCheckOutcome::HardBlocked { reason };
        }
        if scope.is_hard_blocked() {
            let reason = format!("{} is permanently hard-blocked by Cloak's Personal Permission Center.", scope.title());
            self.record_audit(app_id, app_name, scope, "hard_blocked", &reason);
            return PermissionCheckOutcome::HardBlocked { reason };
        }
        let outcome = self.with_grants_lock(|s| {
            if s.grants.corrupt_error.is_some() { return None; }
            let before = s.grants.data.len();
            s.grants.data.retain(|g| g.is_retained(now));
            if s.grants.data.len() != before { let _ = s.save_grants(); }
            if let Some(pos) = s.grants.data.iter().position(|g| g.app_id == app_id && g.scope == scope && g.is_active(now)) {
                let grant = s.grants.data[pos].clone();
                if let Some(rem) = s.grants.data[pos].remaining_uses {
                    if rem <= 1 {
                        let removed = s.grants.data.remove(pos);
                        s.active_budget_holds.retain(|_, h| h.grant_id != removed.id);
                    } else {
                        s.grants.data[pos].remaining_uses = Some(rem - 1);
                    }
                    let _ = s.save_grants();
                }
                return Some(grant);
            }
            None
        });
        if let Some(reason) = self.grants.corrupt_msg("Permission grant store") {
            return PermissionCheckOutcome::HardBlocked { reason };
        }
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
        if let Some(msg) = self.grants.corrupt_msg("Permission grant store") {
            return Err(msg);
        }
        if scope.is_hard_blocked() {
            return Err(format!("{} is hard-blocked and can never be granted.", scope.title()));
        }
        if scope == ContextPermissionScope::DraftStarfishTx && allowed_output_folder.is_some() {
            return Err("Starfish proposals can only go to Private Inbox.".into());
        }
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
        self.with_grants_lock(|s| {
            if let Some(msg) = s.grants.corrupt_msg("Permission grant store") {
                return Err(msg);
            }
            let prev_grants = s.grants.data.clone();
            let replaced_ids: Vec<Uuid> = s.grants.data.iter()
                .filter(|g| g.app_id == app_id && g.scope == scope)
                .map(|g| g.id)
                .collect();
            s.grants.data.retain(|g| !(g.app_id == app_id && g.scope == scope));
            s.grants.data.push(grant.clone());
            if let Err(err) = s.save_grants() {
                s.grants.data = prev_grants;
                return Err(format!("Failed to persist permission grant: {err}"));
            }
            if !replaced_ids.is_empty() {
                s.active_budget_holds.retain(|_, h| !replaced_ids.contains(&h.grant_id));
            }
            Ok(())
        })?;
        self.record_audit(app_id, &app_name, scope, "allowed", &format!("Granted ({duration:?})"));
        Ok(grant)
    }

    fn active_held_for_grant(&self, grant_id: Uuid) -> u64 {
        self.active_budget_holds
            .values()
            .filter(|h| h.grant_id == grant_id)
            .fold(0u64, |acc, h| acc.saturating_add(h.max_micro_usd))
    }

    fn constraining_budget_grant_in(&self, grants: &[PermissionGrant], app_id: Uuid, now: DateTime<Utc>) -> Option<(Uuid, u64)> {
        grants
            .iter()
            .filter(|g| g.app_id == app_id && g.is_retained(now))
            .filter_map(|g| {
                let rem = g.remaining_inference_budget_micro_usd()?;
                Some((g.id, rem.saturating_sub(self.active_held_for_grant(g.id))))
            })
            .min_by_key(|&(_, rem)| rem)
    }

    fn constraining_budget_grant(&self, app_id: Uuid, now: DateTime<Utc>) -> Option<(Uuid, u64)> {
        self.constraining_budget_grant_in(&self.grants.data, app_id, now)
    }

    pub fn active_inference_budget_remaining_micro_usd(&self, app_id: Uuid, now: DateTime<Utc>) -> Option<u64> {
        let (grants, corrupt) = self.grants.snapshot();
        if corrupt.is_some() {
            return Some(0);
        }
        self.constraining_budget_grant_in(&grants, app_id, now).map(|(_, rem)| rem)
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
        self.grants.sync();
        if let Some(msg) = self.grants.corrupt_msg("Permission grant store") {
            return Err(msg);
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
        let matched = self.with_grants_lock(|s| {
            if let Some(g) = s.grants.data.iter_mut().find(|g| g.id == grant_id && g.inference_budget_micro_usd.is_some()) {
                g.inference_spent_micro_usd = g.inference_spent_micro_usd.saturating_add(micro_usd);
                let _ = s.save_grants();
                true
            } else {
                false
            }
        });
        if !matched {
            // Fallback if the original grant was replaced while a hold was in flight.
            self.record_inference_spend(app_id, micro_usd, now);
        }
    }

    pub fn settle_inference_budget_hold(&mut self, hold_id: Uuid, actual_micro_usd: u64, now: DateTime<Utc>) {
        if let Some(hold) = self.active_budget_holds.remove(&hold_id) {
            self.record_inference_spend_for_grant(hold.grant_id, hold.app_id, actual_micro_usd, now);
        }
    }

    pub fn charge_ambiguous_inference_budget_hold(&mut self, hold_id: Uuid, now: DateTime<Utc>) {
        if let Some(hold) = self.active_budget_holds.remove(&hold_id) {
            self.record_inference_spend_for_grant(hold.grant_id, hold.app_id, hold.max_micro_usd, now);
        }
    }

    pub fn release_inference_budget_hold(&mut self, hold_id: Uuid) { self.active_budget_holds.remove(&hold_id); }

    pub fn record_inference_spend(&mut self, app_id: Uuid, micro_usd: u64, now: DateTime<Utc>) {
        if micro_usd == 0 { return; }
        self.with_grants_lock(|s| {
            let target_id = s.constraining_budget_grant(app_id, now).map(|(id, _)| id);
            if let Some(gid) = target_id
                && let Some(g) = s.grants.data.iter_mut().find(|g| g.id == gid)
            {
                g.inference_spent_micro_usd = g.inference_spent_micro_usd.saturating_add(micro_usd);
                let _ = s.save_grants();
            }
        });
    }

    pub fn revoke(&mut self, grant_id: Uuid) -> bool {
        let removed = self.with_grants_lock(|s| {
            let pos = s.grants.data.iter().position(|g| g.id == grant_id)?;
            let r = s.grants.data.remove(pos);
            s.active_budget_holds.retain(|_, h| h.grant_id != grant_id);
            let _ = s.save_grants();
            Some(r)
        });
        let Some(removed) = removed else { return false };
        self.record_audit(removed.app_id, &removed.app_name, removed.scope, "revoked", "Grant revoked by user.");
        true
    }

    pub fn record_audit(&mut self, app_id: Uuid, app_name: &str, scope: ContextPermissionScope, decision: &str, detail: &str) {
        let p = self.audit.path.clone();
        let entry = PermissionAuditEntry { id: Uuid::new_v4(), timestamp: Utc::now(), app_id, app_name: app_name.into(), scope, decision: decision.into(), detail: detail.into() };
        let _ = storage::with_file_lock::<(), std::io::Error>(&p, || {
            self.audit.sync();
            self.audit.data.insert(0, entry);
            self.audit.data.truncate(MAX_PERMISSION_AUDIT_ENTRIES);
            let res = self.audit.save_checked("Permission audit store", false);
            let _ = self.record_persist(res);
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn starfish_proposals_require_a_separate_per_app_grant() {
        use ContextPermissionScope::{DraftStarfishTx, WriteDrafts};
        use PermissionCheckOutcome::{Allowed, NeedsPrompt};
        use PermissionDuration::{Once, UntilRevoked};

        let dir = tempfile::tempdir().unwrap();
        let mut center = PermissionCenter::open(dir.path());
        let (a, b, now) = (Uuid::new_v4(), Uuid::new_v4(), Utc::now());
        assert_eq!(ContextPermissionScope::parse(DraftStarfishTx.as_str()), Some(DraftStarfishTx));
        center.grant(a, "A", WriteDrafts, UntilRevoked, vec![], now).unwrap();
        assert_eq!(center.check_and_consume(a, "A", DraftStarfishTx, now), NeedsPrompt);
        assert!(center.grant_with_options(a, "A", DraftStarfishTx, Once, vec![], Some("folder".into()), None, now).is_err());
        center.grant(a, "A", DraftStarfishTx, Once, vec![], now).unwrap();
        assert_eq!(center.check_and_consume(b, "B", DraftStarfishTx, now), NeedsPrompt);
        assert!(center.granted_scopes(a, now).unwrap().contains(&DraftStarfishTx));
        assert!(matches!(center.check_and_consume(a, "A", DraftStarfishTx, now), Allowed { .. }));
        assert_eq!(center.check_and_consume(a, "A", DraftStarfishTx, now), NeedsPrompt);
        let grant = center.grant(b, "B", DraftStarfishTx, UntilRevoked, vec![], now).unwrap();
        assert_eq!(center.check_and_consume(b, "B", WriteDrafts, now), NeedsPrompt);
        assert!(center.revoke(grant.id));
        assert_eq!(center.check_and_consume(b, "B", DraftStarfishTx, now), NeedsPrompt);
    }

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
        // P0 / CRS-10: exhausted grant MUST NOT be pruned fail-open to unlimited spend after list_active_grants / check_and_consume!
        assert_eq!(center.check_and_consume(app_id, "Codex", ContextPermissionScope::ReadProjects, now), PermissionCheckOutcome::NeedsPrompt);
        assert_eq!(center.active_inference_budget_remaining_micro_usd(app_id, now), Some(0));
        assert!(center.reserve_inference_budget(app_id, 1, now).is_err());
        // CR2-N1: External CLI revoke takes effect immediately in running PermissionCenter.
        let g = center.grant(app_id, "Codex", ContextPermissionScope::ReadMemory, PermissionDuration::OneHour, vec![], now).unwrap();
        assert!(PermissionCenter::open(dir.path()).revoke(g.id));
        assert_eq!(center.check_and_consume(app_id, "Codex", ContextPermissionScope::ReadMemory, now), PermissionCheckOutcome::NeedsPrompt);
    }

    #[test]
    fn p0_corrupt_grants_quarantined_fail_closed_and_per_grant_holds_never_double_charge() {
        let dir = tempfile::tempdir().unwrap();
        let perms_dir = dir.path().join("permissions");
        fs::create_dir_all(&perms_dir).unwrap();
        fs::write(perms_dir.join("grants.json"), b"{corrupt-json").unwrap();
        let mut corrupt_center = PermissionCenter::open(dir.path());
        let (app_id, now) = (Uuid::new_v4(), Utc::now());
        assert!(corrupt_center.is_corrupted() && corrupt_center.is_grants_corrupted());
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
