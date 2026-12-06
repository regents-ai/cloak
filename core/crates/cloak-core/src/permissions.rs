//! Owner-only execution-boundary Personal Permission Center governing external agent access
//! to Cloak's Local Context API (Library, Portable AI Profile, Memory, Projects, scoped Drafts)
//! and temporary inference spend budgets — cross-platform parity with macOS `PermissionCenter.swift`.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::portable_profile::{AIProfileCategory, ensure_private_dir};
use crate::storage::{default_data_dir, write_owner_only_atomically};

pub const MAX_PERMISSION_AUDIT_EVENTS: usize = 200;

/// Fine-grained capabilities enforced at Cloak's execution boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AgentPermissionScope {
    #[serde(rename = "read_library_files")]
    ReadLibraryFiles,
    #[serde(rename = "read_ai_profile")]
    ReadAIProfile,
    #[serde(rename = "read_memory")]
    ReadMemory,
    #[serde(rename = "read_projects")]
    ReadProjects,
    #[serde(rename = "write_drafts")]
    WriteDrafts,
    #[serde(rename = "read_financial_info")]
    ReadFinancialInfo,
    #[serde(rename = "external_publication")]
    ExternalPublication,
}

impl AgentPermissionScope {
    pub const GRANTABLE_SCOPES: [Self; 5] = [
        Self::ReadLibraryFiles,
        Self::ReadAIProfile,
        Self::ReadMemory,
        Self::ReadProjects,
        Self::WriteDrafts,
    ];

    pub const HARD_BLOCKED_SCOPES: [Self; 2] = [Self::ReadFinancialInfo, Self::ExternalPublication];

    pub fn raw_key(self) -> &'static str {
        match self {
            Self::ReadLibraryFiles => "read_library_files",
            Self::ReadAIProfile => "read_ai_profile",
            Self::ReadMemory => "read_memory",
            Self::ReadProjects => "read_projects",
            Self::WriteDrafts => "write_drafts",
            Self::ReadFinancialInfo => "read_financial_info",
            Self::ExternalPublication => "external_publication",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::ReadLibraryFiles => "Read approved Library files",
            Self::ReadAIProfile => "Retrieve Portable AI Profile",
            Self::ReadMemory => "Retrieve local Memory",
            Self::ReadProjects => "Read project context",
            Self::WriteDrafts => "Write drafts to approved output",
            Self::ReadFinancialInfo => "Private financial information",
            Self::ExternalPublication => "External publication",
        }
    }

    pub fn is_hard_blocked(self) -> bool {
        matches!(self, Self::ReadFinancialInfo | Self::ExternalPublication)
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "read_library_files" | "library" => Some(Self::ReadLibraryFiles),
            "read_ai_profile" | "profile" => Some(Self::ReadAIProfile),
            "read_memory" | "memory" => Some(Self::ReadMemory),
            "read_projects" | "projects" => Some(Self::ReadProjects),
            "write_drafts" | "drafts" => Some(Self::WriteDrafts),
            "read_financial_info" | "financial" => Some(Self::ReadFinancialInfo),
            "external_publication" | "publish" => Some(Self::ExternalPublication),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PermissionDuration {
    #[serde(rename = "once")]
    Once,
    #[serde(rename = "one_hour")]
    OneHour,
    #[serde(rename = "until_revoked")]
    UntilRevoked,
}

impl PermissionDuration {
    pub fn raw_key(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::OneHour => "one_hour",
            Self::UntilRevoked => "until_revoked",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Once => "Allow once",
            Self::OneHour => "Allow for 1 hour",
            Self::UntilRevoked => "Allow until revoked",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionGrant {
    pub id: Uuid,
    pub app_id: Uuid,
    pub app_name: String,
    pub scopes: HashSet<AgentPermissionScope>,
    #[serde(default = "all_profile_categories")]
    pub allowed_profile_categories: HashSet<AIProfileCategory>,
    #[serde(default)]
    pub allowed_folders: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_output_folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inference_budget_micro_usd: Option<u64>,
    #[serde(default)]
    pub inference_spent_micro_usd: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    pub duration: PermissionDuration,
    pub created_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_uses: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<DateTime<Utc>>,
}

fn all_profile_categories() -> HashSet<AIProfileCategory> {
    AIProfileCategory::ALL.into_iter().collect()
}

impl PermissionGrant {
    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        if self.revoked_at.is_some() {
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
        !self.scopes.is_empty()
    }

    pub fn covers(
        &self,
        scope: AgentPermissionScope,
        requested_categories: Option<&HashSet<AIProfileCategory>>,
        now: DateTime<Utc>,
    ) -> bool {
        if scope.is_hard_blocked() || !self.is_active(now) || !self.scopes.contains(&scope) {
            return false;
        }
        if scope == AgentPermissionScope::ReadAIProfile {
            if let Some(req) = requested_categories
                && !req.is_empty()
            {
                return self.allowed_profile_categories.intersection(req).next().is_some();
            }
            return !self.allowed_profile_categories.is_empty();
        }
        true
    }

    pub fn remaining_inference_budget_micro_usd(&self) -> Option<u64> {
        self.inference_budget_micro_usd
            .map(|cap| cap.saturating_sub(self.inference_spent_micro_usd))
    }

    pub fn expiry_summary(&self, now: DateTime<Utc>) -> String {
        if self.revoked_at.is_some() {
            return "Revoked".to_string();
        }
        if let Some(uses) = self.remaining_uses {
            return if uses > 0 {
                format!("{uses} use left")
            } else {
                "Used".to_string()
            };
        }
        if let Some(exp) = self.expires_at {
            let secs = (exp - now).num_seconds();
            if secs <= 0 {
                return "Expired".to_string();
            }
            let mins = ((secs + 59) / 60).max(1);
            return format!("Expires in {mins}m");
        }
        "Until revoked".to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionAuditVerdict {
    #[serde(rename = "allowed_grant")]
    AllowedByGrant,
    #[serde(rename = "allowed_prompt")]
    AllowedByPrompt,
    #[serde(rename = "denied_user")]
    DeniedByUser,
    #[serde(rename = "denied_no_grant")]
    DeniedNoGrant,
    #[serde(rename = "denied_forbidden")]
    DeniedForbiddenScope,
    #[serde(rename = "revoked")]
    Revoked,
}

impl PermissionAuditVerdict {
    pub fn is_allowed(self) -> bool {
        matches!(self, Self::AllowedByGrant | Self::AllowedByPrompt)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionAuditEvent {
    pub id: Uuid,
    pub timestamp: DateTime<Utc>,
    pub app_id: Uuid,
    pub app_name: String,
    pub endpoint: String,
    pub scope: AgentPermissionScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    pub verdict: PermissionAuditVerdict,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionCheckResult {
    Allowed(Box<PermissionGrant>),
    Denied { code: String, message: String },
}

/// Parameters for manually creating a scoped agent grant.
#[derive(Debug, Clone)]
pub struct NewPermissionGrant {
    pub app_id: Uuid,
    pub app_name: String,
    pub scopes: HashSet<AgentPermissionScope>,
    pub allowed_profile_categories: HashSet<AIProfileCategory>,
    pub allowed_folders: Vec<String>,
    pub allowed_output_folder: Option<String>,
    pub inference_budget_micro_usd: Option<u64>,
    pub purpose: Option<String>,
    pub duration: PermissionDuration,
}

impl NewPermissionGrant {
    pub fn new(
        app_id: Uuid,
        app_name: impl Into<String>,
        scopes: impl IntoIterator<Item = AgentPermissionScope>,
        duration: PermissionDuration,
    ) -> Self {
        Self {
            app_id,
            app_name: app_name.into(),
            scopes: scopes.into_iter().collect(),
            allowed_profile_categories: all_profile_categories(),
            allowed_folders: Vec::new(),
            allowed_output_folder: None,
            inference_budget_micro_usd: None,
            purpose: None,
            duration,
        }
    }
}

/// Owner-only execution-boundary Personal Permission Center.
pub struct PermissionCenter {
    folder: PathBuf,
    grants: Vec<PermissionGrant>,
    audit_log: Vec<PermissionAuditEvent>,
    clock: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
}

impl PermissionCenter {
    pub fn default_folder() -> PathBuf {
        default_data_dir().join("permissions")
    }

    pub fn open(folder: impl Into<PathBuf>) -> Self {
        Self::open_with_clock(folder, Arc::new(Utc::now))
    }

    pub fn open_with_clock(
        folder: impl Into<PathBuf>,
        clock: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
    ) -> Self {
        let folder = folder.into();
        let mut center = Self {
            folder,
            grants: Vec::new(),
            audit_log: Vec::new(),
            clock,
        };
        center.load_from_disk();
        center
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn grants(&self) -> &[PermissionGrant] {
        &self.grants
    }

    pub fn audit_log(&self) -> &[PermissionAuditEvent] {
        &self.audit_log
    }

    pub fn active_grants(&self) -> Vec<PermissionGrant> {
        let now = (self.clock)();
        self.grants
            .iter()
            .filter(|g| g.is_active(now))
            .cloned()
            .collect()
    }

    pub fn active_grants_for_app(&self, app_id: Uuid) -> Vec<PermissionGrant> {
        let now = (self.clock)();
        self.grants
            .iter()
            .filter(|g| g.app_id == app_id && g.is_active(now))
            .cloned()
            .collect()
    }

    pub fn active_inference_budget_remaining_micro_usd(&self, app_id: Uuid) -> Option<u64> {
        let now = (self.clock)();
        self.grants
            .iter()
            .filter(|g| g.app_id == app_id && g.is_active(now))
            .filter_map(PermissionGrant::remaining_inference_budget_micro_usd)
            .min()
    }

    pub fn record_inference_spend(&mut self, app_id: Uuid, micro_usd: u64) {
        if micro_usd == 0 {
            return;
        }
        let now = (self.clock)();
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

    /// Evaluates authorization at the execution boundary (fail-closed by default).
    pub fn authorize(
        &mut self,
        app_id: Uuid,
        app_name: &str,
        scope: AgentPermissionScope,
        endpoint: &str,
        purpose: Option<&str>,
        requested_categories: Option<&HashSet<AIProfileCategory>>,
    ) -> PermissionCheckResult {
        let now = (self.clock)();
        let clean_purpose = sanitize_purpose(purpose, scope);

        if scope.is_hard_blocked() {
            self.record_audit(PermissionAuditEvent {
                id: Uuid::new_v4(),
                timestamp: now,
                app_id,
                app_name: app_name.to_string(),
                endpoint: endpoint.to_string(),
                scope,
                purpose: Some(clean_purpose),
                verdict: PermissionAuditVerdict::DeniedForbiddenScope,
                detail: format!("{} is not permitted via Context API.", scope.title()),
            });
            return PermissionCheckResult::Denied {
                code: "permission_forbidden".into(),
                message: format!("{} is not permitted for connected agents.", scope.title()),
            };
        }

        if let Some(idx) = self
            .grants
            .iter()
            .position(|g| g.app_id == app_id && g.covers(scope, requested_categories, now))
        {
            if let Some(uses) = self.grants[idx].remaining_uses {
                self.grants[idx].remaining_uses = Some(uses.saturating_sub(1));
                self.persist_grants();
            }
            let matched = self.grants[idx].clone();
            self.record_audit(PermissionAuditEvent {
                id: Uuid::new_v4(),
                timestamp: now,
                app_id,
                app_name: app_name.to_string(),
                endpoint: endpoint.to_string(),
                scope,
                purpose: Some(clean_purpose),
                verdict: PermissionAuditVerdict::AllowedByGrant,
                detail: format!("Matched {} grant.", matched.duration.label().to_lowercase()),
            });
            return PermissionCheckResult::Allowed(Box::new(matched));
        }

        self.record_audit(PermissionAuditEvent {
            id: Uuid::new_v4(),
            timestamp: now,
            app_id,
            app_name: app_name.to_string(),
            endpoint: endpoint.to_string(),
            scope,
            purpose: Some(clean_purpose),
            verdict: PermissionAuditVerdict::DeniedNoGrant,
            detail: format!("No active permission grant for {}.", scope.title()),
        });
        PermissionCheckResult::Denied {
            code: "permission_denied".into(),
            message: format!(
                "Access to {} is not granted for {app_name}. Approve it in Cloak Permissions.",
                scope.title()
            ),
        }
    }

    /// Issues a scoped grant (strips hard-blocked scopes and refuses to persist empty grants).
    pub fn grant(&mut self, spec: NewPermissionGrant) -> PermissionGrant {
        let now = (self.clock)();
        let filtered_scopes: HashSet<AgentPermissionScope> = spec
            .scopes
            .into_iter()
            .filter(|s| !s.is_hard_blocked())
            .collect();
        let (expires_at, remaining_uses) = match spec.duration {
            PermissionDuration::Once => (Some(now + Duration::seconds(300)), Some(1)),
            PermissionDuration::OneHour => (Some(now + Duration::seconds(3_600)), None),
            PermissionDuration::UntilRevoked => (None, None),
        };
        let grant = PermissionGrant {
            id: Uuid::new_v4(),
            app_id: spec.app_id,
            app_name: spec.app_name,
            scopes: filtered_scopes,
            allowed_profile_categories: spec.allowed_profile_categories,
            allowed_folders: spec
                .allowed_folders
                .into_iter()
                .map(|p| canonical_or_raw(&p))
                .filter(|p| !p.is_empty())
                .collect(),
            allowed_output_folder: spec.allowed_output_folder.and_then(|p| {
                let c = canonical_or_raw(&p);
                (!c.is_empty()).then_some(c)
            }),
            inference_budget_micro_usd: spec.inference_budget_micro_usd,
            inference_spent_micro_usd: 0,
            purpose: spec.purpose.and_then(|p| {
                let t = p.trim();
                (!t.is_empty()).then(|| t.to_string())
            }),
            duration: spec.duration,
            created_at: now,
            expires_at,
            remaining_uses,
            revoked_at: None,
        };
        if grant.scopes.is_empty() {
            return grant;
        }
        self.grants.insert(0, grant.clone());
        let cutoff = now - Duration::days(7);
        self.grants
            .retain(|g| g.is_active(now) || g.created_at >= cutoff);
        self.persist_grants();
        grant
    }

    pub fn revoke(&mut self, grant_id: Uuid) -> bool {
        let now = (self.clock)();
        let Some(idx) = self.grants.iter().position(|g| g.id == grant_id) else {
            return false;
        };
        if self.grants[idx].revoked_at.is_some() {
            return false;
        }
        self.grants[idx].revoked_at = Some(now);
        let target = self.grants[idx].clone();
        self.persist_grants();
        if let Some(&scope) = target.scopes.iter().next() {
            self.record_audit(PermissionAuditEvent {
                id: Uuid::new_v4(),
                timestamp: now,
                app_id: target.app_id,
                app_name: target.app_name,
                endpoint: "permission_center".to_string(),
                scope,
                purpose: target.purpose,
                verdict: PermissionAuditVerdict::Revoked,
                detail: "Grant revoked by user.".into(),
            });
        }
        true
    }

    pub fn revoke_all_for_app(&mut self, app_id: Uuid) {
        let now = (self.clock)();
        let mut changed = false;
        for g in &mut self.grants {
            if g.app_id == app_id && g.is_active(now) {
                g.revoked_at = Some(now);
                changed = true;
            }
        }
        if changed {
            self.persist_grants();
        }
    }

    pub fn append_outcome_audit(
        &mut self,
        app_id: Uuid,
        endpoint: &str,
        scope: AgentPermissionScope,
        detail: String,
    ) {
        let now = (self.clock)();
        if let Some(ev) = self.audit_log.iter_mut().find(|e| {
            e.app_id == app_id
                && e.endpoint == endpoint
                && e.scope == scope
                && e.verdict.is_allowed()
                && (now - e.timestamp).num_seconds().abs() < 5
        }) {
            ev.detail = detail;
            self.persist_audit();
        }
    }

    fn record_audit(&mut self, event: PermissionAuditEvent) {
        self.audit_log.insert(0, event);
        if self.audit_log.len() > MAX_PERMISSION_AUDIT_EVENTS {
            self.audit_log.truncate(MAX_PERMISSION_AUDIT_EVENTS);
        }
        self.persist_audit();
    }

    fn grants_path(&self) -> PathBuf {
        self.folder.join("grants.json")
    }

    fn audit_path(&self) -> PathBuf {
        self.folder.join("audit.json")
    }

    fn load_from_disk(&mut self) {
        if let Ok(data) = fs::read(self.grants_path())
            && let Ok(decoded) = serde_json::from_slice::<Vec<PermissionGrant>>(&data)
        {
            self.grants = decoded;
        }
        if let Ok(data) = fs::read(self.audit_path())
            && let Ok(decoded) = serde_json::from_slice::<Vec<PermissionAuditEvent>>(&data)
        {
            self.audit_log = decoded;
        }
    }

    fn persist_grants(&self) {
        if ensure_private_dir(&self.folder).is_ok()
            && let Ok(bytes) = serde_json::to_vec_pretty(&self.grants)
        {
            let _ = write_owner_only_atomically(&self.grants_path(), &bytes);
        }
    }

    fn persist_audit(&self) {
        if ensure_private_dir(&self.folder).is_ok()
            && let Ok(bytes) = serde_json::to_vec_pretty(&self.audit_log)
        {
            let _ = write_owner_only_atomically(&self.audit_path(), &bytes);
        }
    }
}

fn sanitize_purpose(raw: Option<&str>, fallback: AgentPermissionScope) -> String {
    let cleaned = raw
        .unwrap_or("")
        .replace("\r\n", " ")
        .replace('\n', " ")
        .trim()
        .to_string();
    if cleaned.is_empty() {
        fallback.title().to_string()
    } else if cleaned.chars().count() > 160 {
        cleaned.chars().take(160).collect()
    } else {
        cleaned
    }
}

fn canonical_or_raw(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    fs::canonicalize(trimmed)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| trimmed.to_string())
}
