//! Personal Permission Center (`<data_dir>/permissions/{grants,audit}.json`, owner-only `0600`).
//!
//! Governs host-side Local Context API access (`/v1/context/*` and `/v1/context/mcp`):
//! - 4 grantable scopes: `read_library_files`, `read_ai_profile`, `read_memory`, `read_projects`
//! - 2 hard-blocked scopes: `read_financial_info`, `external_publication` (always `403 permission_forbidden`)
//! - Durations: `once` (5 min / 1 use), `one_hour`, `until_revoked`.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ai_profile::AiProfileCategory;
use crate::storage::{make_owner_only_dir, write_owner_only_atomically};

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
        Self::ReadLibraryFiles,
        Self::ReadAiProfile,
        Self::ReadMemory,
        Self::ReadProjects,
        Self::WriteDrafts,
        Self::ReadFinancialInfo,
        Self::ExternalPublication,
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
    /// Optional approved output folder for `write_drafts` (None defaults to Private Inbox).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_output_folder: Option<String>,
    /// Optional temporary inference spend cap (micro-USD) enforced at `Door`'s execution boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inference_budget_micro_usd: Option<u64>,
    #[serde(default)]
    pub inference_spent_micro_usd: u64,
}

impl PermissionGrant {
    pub fn remaining_inference_budget_micro_usd(&self) -> Option<u64> {
        self.inference_budget_micro_usd
            .map(|cap| cap.saturating_sub(self.inference_spent_micro_usd))
    }

    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        if self.scope.is_hard_blocked() {
            return false;
        }
        if let Some(exp) = self.expires_at
            && now >= exp
        {
            return false;
        }
        if let Some(uses) = self.remaining_uses
            && uses == 0
        {
            return false;
        }
        true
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
    /// `"allowed"` | `"denied"` | `"hard_blocked"` | `"timed_out"` | `"revoked"`
    pub decision: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionCheckOutcome {
    Allowed { grant: PermissionGrant },
    HardBlocked { reason: String },
    NeedsPrompt,
}

pub struct PermissionCenter {
    grants_path: PathBuf,
    audit_path: PathBuf,
    grants: Vec<PermissionGrant>,
    audit: Vec<PermissionAuditEntry>,
}

impl PermissionCenter {
    pub fn open(data_dir: &Path) -> Self {
        let dir = data_dir.join("permissions");
        let grants_path = dir.join("grants.json");
        let audit_path = dir.join("audit.json");
        let grants = fs::read(&grants_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<PermissionGrant>>(&b).ok())
            .unwrap_or_default();
        let audit = fs::read(&audit_path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<PermissionAuditEntry>>(&b).ok())
            .unwrap_or_default();
        Self {
            grants_path,
            audit_path,
            grants,
            audit,
        }
    }

    pub fn list_active_grants(&mut self, now: DateTime<Utc>) -> Vec<PermissionGrant> {
        let before = self.grants.len();
        self.grants.retain(|g| g.is_active(now));
        if self.grants.len() != before {
            self.persist_grants();
        }
        self.grants.clone()
    }

    pub fn list_audit(&self) -> Vec<PermissionAuditEntry> {
        let mut out = self.audit.clone();
        out.sort_by_key(|a| std::cmp::Reverse(a.timestamp));
        out
    }

    /// Evaluates whether `app_id` currently holds a valid grant for `scope`, consuming 1 use
    /// on `PermissionDuration::Once` grants automatically.
    pub fn check_and_consume(
        &mut self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
        now: DateTime<Utc>,
    ) -> PermissionCheckOutcome {
        if scope.is_hard_blocked() {
            let reason = format!(
                "{} is permanently hard-blocked by Cloak's Personal Permission Center.",
                scope.title()
            );
            self.record_audit(app_id, app_name, scope, "hard_blocked", &reason);
            return PermissionCheckOutcome::HardBlocked { reason };
        }

        self.grants.retain(|g| g.is_active(now));
        if let Some(pos) = self
            .grants
            .iter()
            .position(|g| g.app_id == app_id && g.scope == scope && g.is_active(now))
        {
            let grant = self.grants[pos].clone();
            if let Some(rem) = self.grants[pos].remaining_uses {
                if rem <= 1 {
                    self.grants.remove(pos);
                } else {
                    self.grants[pos].remaining_uses = Some(rem - 1);
                }
                self.persist_grants();
            }
            self.record_audit(
                app_id,
                app_name,
                scope,
                "allowed",
                "Active permission grant matched.",
            );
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
        self.grant_with_options(
            app_id,
            app_name,
            scope,
            duration,
            allowed_profile_categories,
            None,
            None,
            now,
        )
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
            return Err(format!(
                "{} is hard-blocked and can never be granted.",
                scope.title()
            ));
        }
        let app_name = app_name.into();
        let (expires_at, remaining_uses) = match duration {
            PermissionDuration::Once => (Some(now + Duration::minutes(5)), Some(1)),
            PermissionDuration::OneHour => (Some(now + Duration::hours(1)), None),
            PermissionDuration::UntilRevoked => (None, None),
        };
        let cats = if scope == ContextPermissionScope::ReadAiProfile
            && allowed_profile_categories.is_empty()
        {
            AiProfileCategory::ALL.to_vec()
        } else {
            allowed_profile_categories
        };
        let clean_output_folder = allowed_output_folder
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty());
        // Replace any existing grant for same (app, scope)
        self.grants
            .retain(|g| !(g.app_id == app_id && g.scope == scope));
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
            allowed_output_folder: clean_output_folder,
            inference_budget_micro_usd: inference_budget_micro_usd.filter(|&v| v > 0),
            inference_spent_micro_usd: 0,
        };
        self.grants.push(grant.clone());
        self.persist_grants();
        self.record_audit(
            app_id,
            &app_name,
            scope,
            "allowed",
            &format!("Granted ({duration:?})"),
        );
        Ok(grant)
    }

    /// Returns the tightest remaining temporary inference budget (in micro-USD) across all
    /// active grants for `app_id`, or `None` if no temporary grant budget is active.
    pub fn active_inference_budget_remaining_micro_usd(
        &self,
        app_id: Uuid,
        now: DateTime<Utc>,
    ) -> Option<u64> {
        self.grants
            .iter()
            .filter(|g| g.app_id == app_id && g.is_active(now))
            .filter_map(PermissionGrant::remaining_inference_budget_micro_usd)
            .min()
    }

    /// Records settled cloud spend against any active temporary-budget grants for `app_id`.
    pub fn record_inference_spend(&mut self, app_id: Uuid, micro_usd: u64, now: DateTime<Utc>) {
        if micro_usd == 0 {
            return;
        }
        let mut changed = false;
        for g in &mut self.grants {
            if g.app_id == app_id && g.is_active(now) && g.inference_budget_micro_usd.is_some() {
                g.inference_spent_micro_usd = g.inference_spent_micro_usd.saturating_add(micro_usd);
                changed = true;
            }
        }
        if changed {
            self.persist_grants();
        }
    }

    pub fn revoke(&mut self, grant_id: Uuid) -> bool {
        let Some(pos) = self.grants.iter().position(|g| g.id == grant_id) else {
            return false;
        };
        let removed = self.grants.remove(pos);
        self.persist_grants();
        self.record_audit(
            removed.app_id,
            &removed.app_name,
            removed.scope,
            "revoked",
            "Grant revoked by user.",
        );
        true
    }

    pub fn record_audit(
        &mut self,
        app_id: Uuid,
        app_name: &str,
        scope: ContextPermissionScope,
        decision: &str,
        detail: &str,
    ) {
        self.audit.insert(
            0,
            PermissionAuditEntry {
                id: Uuid::new_v4(),
                timestamp: Utc::now(),
                app_id,
                app_name: app_name.to_string(),
                scope,
                decision: decision.to_string(),
                detail: detail.to_string(),
            },
        );
        self.audit.truncate(MAX_PERMISSION_AUDIT_ENTRIES);
        self.persist_audit();
    }

    fn persist_grants(&self) {
        if let Some(parent) = self.grants_path.parent() {
            let _ = make_owner_only_dir(parent);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.grants) {
            let _ = write_owner_only_atomically(&self.grants_path, &bytes);
        }
    }

    fn persist_audit(&self) {
        if let Some(parent) = self.audit_path.parent() {
            let _ = make_owner_only_dir(parent);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.audit) {
            let _ = write_owner_only_atomically(&self.audit_path, &bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hard_blocks_financial_and_publish_and_consumes_once_grant() {
        let dir = tempfile::tempdir().unwrap();
        let mut center = PermissionCenter::open(dir.path());
        let app_id = Uuid::new_v4();
        let now = Utc::now();

        assert!(matches!(
            center.check_and_consume(
                app_id,
                "Claude Code",
                ContextPermissionScope::ReadFinancialInfo,
                now
            ),
            PermissionCheckOutcome::HardBlocked { .. }
        ));
        assert!(
            center
                .grant(
                    app_id,
                    "Claude Code",
                    ContextPermissionScope::ExternalPublication,
                    PermissionDuration::OneHour,
                    vec![],
                    now
                )
                .is_err()
        );

        center
            .grant(
                app_id,
                "Claude Code",
                ContextPermissionScope::ReadMemory,
                PermissionDuration::Once,
                vec![],
                now,
            )
            .unwrap();
        assert!(matches!(
            center.check_and_consume(
                app_id,
                "Claude Code",
                ContextPermissionScope::ReadMemory,
                now
            ),
            PermissionCheckOutcome::Allowed { .. }
        ));
        // Second call requires a fresh prompt because Once had 1 use
        assert_eq!(
            center.check_and_consume(
                app_id,
                "Claude Code",
                ContextPermissionScope::ReadMemory,
                now
            ),
            PermissionCheckOutcome::NeedsPrompt
        );
    }
}
