//! Structured preference records, optional guides, scopes, and agent session-start DTOs.

use chrono::{DateTime, Utc};
use cloak_core::ai_profile::AiProfileCategory;
use cloak_core::privacy_shield::PrivacyShield;
use onefold::config::RuntimeKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use thiserror::Error;
use uuid::Uuid;

pub const DEFAULT_PREFERENCE_BUDGET_BYTES: usize = 3_200;
pub const MAX_SHORT_PREFERENCE_CHARS: usize = 500;
pub const MAX_GUIDE_BODY_BYTES: usize = 32 * 1024;

#[derive(Debug, Error)]
pub enum PreferencesError {
    #[error("preference text cannot be empty")]
    EmptyText,
    #[error("preference or guide not found: {0}")]
    NotFound(String),
    #[error("guide parsing failed: {0}")]
    InvalidGuide(String),
    #[error("Onefold error: {0}")]
    Onefold(String),
    #[error("share plan not found or expired: {0}")]
    SharePlanNotFound(String),
    #[error("share plan digest mismatch; re-preview before applying")]
    SharePlanDigestMismatch,
    #[error("explicit owner approval is required before copying preferences to external apps")]
    OwnerApprovalRequired,
    #[error("no external destination apps selected")]
    NoDestinationsSelected,
    #[error("destination already managed externally by another Onefold folder: {0}")]
    ExternalOwnerConflict(String),
    #[error("agent session preference revision was revoked; start a new conversation")]
    RevisionRevoked,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("canonicalization error: {0}")]
    Jcs(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreferenceStatus {
    Pending,
    Approved,
    Dismissed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreferenceScope {
    OnThisDeviceCloakAgent,
    LocalChat,
    ShareableExternal,
}

impl PreferenceScope {
    pub const fn label(self) -> &'static str {
        match self {
            Self::OnThisDeviceCloakAgent => "On this device · Cloak Agent",
            Self::LocalChat => "On this device · Local Chat",
            Self::ShareableExternal => "Eligible for approved app sharing",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PreferenceSource {
    Manual,
    SuggestedFromChat {
        conversation_label: String,
    },
    OnefoldImport {
        source_path: String,
        layer_label: String,
        source_sha256: String,
    },
}

impl PreferenceSource {
    pub fn display_label(&self) -> String {
        match self {
            Self::Manual => "AI Profile · Added manually".into(),
            Self::SuggestedFromChat { conversation_label } => {
                format!("AI Profile · Saved from {conversation_label}")
            }
            Self::OnefoldImport { layer_label, .. } => {
                format!("Onefold import ({layer_label})")
            }
        }
    }
}

/// Authoritative short preference record combining macOS per-item toggle/500-char discipline
/// with Rust category/approval filters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreferenceItem {
    pub id: Uuid,
    pub category: AiProfileCategory,
    pub text: String,
    pub status: PreferenceStatus,
    pub enabled: bool,
    pub scopes: BTreeSet<PreferenceScope>,
    pub source: PreferenceSource,
    /// Optional explicit per-target allowlist for external sharing (empty = none unless opted in).
    #[serde(default)]
    pub approved_share_targets: BTreeSet<ShareTargetApp>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl PreferenceItem {
    pub fn new_approved(
        category: AiProfileCategory,
        text: impl Into<String>,
        scope: PreferenceScope,
        source: PreferenceSource,
    ) -> Result<Self, PreferencesError> {
        Self::new_with_status(category, text, PreferenceStatus::Approved, scope, source)
    }

    pub fn new_candidate(
        category: AiProfileCategory,
        text: impl Into<String>,
        scope: PreferenceScope,
        source: PreferenceSource,
    ) -> Result<Self, PreferencesError> {
        Self::new_with_status(category, text, PreferenceStatus::Pending, scope, source)
    }

    fn new_with_status(
        category: AiProfileCategory,
        text: impl Into<String>,
        status: PreferenceStatus,
        scope: PreferenceScope,
        source: PreferenceSource,
    ) -> Result<Self, PreferencesError> {
        let scrubbed = PrivacyShield::scrub_secrets(&text.into()).0;
        let trimmed: String = scrubbed
            .replace("\r\n", "\n")
            .trim()
            .chars()
            .take(MAX_SHORT_PREFERENCE_CHARS)
            .collect();
        if trimmed.is_empty() {
            return Err(PreferencesError::EmptyText);
        }
        let now = Utc::now();
        let mut scopes = BTreeSet::new();
        scopes.insert(scope);
        Ok(Self {
            id: Uuid::new_v4(),
            category,
            text: trimmed,
            status,
            enabled: true,
            scopes,
            source,
            approved_share_targets: BTreeSet::new(),
            created_at: now,
            updated_at: now,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GuideSource {
    LocalManual,
    OnefoldLocalCopy {
        original_path: String,
        layer_label: String,
        original_sha256: String,
        repurposed_from_runtimes: Vec<String>,
    },
}

/// Optional full-length guide (e.g. Writing or Code review) kept separate from short profile items
/// so imports never silently truncate guide bodies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreferenceGuide {
    pub id: String,
    pub title: String,
    pub when: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inline_hint: Option<String>,
    pub body: String,
    pub status: PreferenceStatus,
    pub enabled: bool,
    pub scopes: BTreeSet<PreferenceScope>,
    #[serde(default)]
    pub approved_share_targets: BTreeSet<ShareTargetApp>,
    pub source: GuideSource,
    pub body_sha256: String,
    /// True when the upstream Onefold module had `references/` files that were excluded by default.
    pub references_excluded: bool,
    pub updated_at: DateTime<Utc>,
}

/// External copy destinations offered by Cloak.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareTargetApp {
    ClaudeCode,
    Codex,
    OpenCode,
    Antigravity,
    GrokBuild,
}

impl ShareTargetApp {
    pub const ALL: &'static [Self] = &[
        Self::ClaudeCode,
        Self::Codex,
        Self::OpenCode,
        Self::Antigravity,
        Self::GrokBuild,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity",
            Self::GrokBuild => "Grok Build",
        }
    }

    pub const fn to_onefold_runtime(self) -> RuntimeKind {
        match self {
            Self::ClaudeCode => RuntimeKind::Claude,
            Self::Codex => RuntimeKind::Codex,
            Self::OpenCode => RuntimeKind::Opencode,
            Self::Antigravity => RuntimeKind::Antigravity,
            Self::GrokBuild => RuntimeKind::Grok,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResolutionDestination {
    LocalChat,
    LocalCloakAgent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OmitReason {
    PersonalizationOff,
    Disabled,
    PendingApproval,
    Dismissed,
    CategoryExcludedByDefault,
    ScopeExcluded,
    SecretBlocked,
    DuplicateOfExistingContext,
    BudgetExceeded,
    GuideNotSelected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OmittedPreference {
    pub id: String,
    pub label: String,
    pub reason: OmitReason,
    pub detail: String,
}

/// Session-start payload delivered ONCE over private pipes to `cloak-agent` / embedded Nanocode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionPreferencesPayload {
    pub revision: String,
    pub item_ids: Vec<String>,
    pub text: String,
}

/// Host-owned persistent preferences state (stored in local app store; never mounted in VMs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreferencesDocument {
    pub schema_version: u32,
    pub chat_personalization_enabled: bool,
    pub agent_personalization_enabled: bool,
    pub enabled_categories: BTreeSet<AiProfileCategory>,
    pub items: Vec<PreferenceItem>,
    /// Imported once, including tombstones. Removing an item must outlive the original file.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub imported_mac_items: BTreeSet<Uuid>,
    pub guides: Vec<PreferenceGuide>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_agent_guide_id: Option<String>,
    pub revision_counter: u64,
    pub revoked_revisions: BTreeSet<String>,
}

impl Default for PreferencesDocument {
    fn default() -> Self {
        let mut enabled_categories = BTreeSet::new();
        enabled_categories.insert(AiProfileCategory::HowIWork);
        enabled_categories.insert(AiProfileCategory::MyInstructions);
        Self {
            schema_version: 1,
            chat_personalization_enabled: true,
            agent_personalization_enabled: false,
            enabled_categories,
            items: Vec::new(),
            imported_mac_items: BTreeSet::new(),
            guides: Vec::new(),
            active_agent_guide_id: None,
            revision_counter: 1,
            revoked_revisions: BTreeSet::new(),
        }
    }
}

impl PreferencesDocument {
    pub fn add_or_update_item(&mut self, item: PreferenceItem) {
        if let Some(slot) = self.items.iter_mut().find(|i| i.id == item.id) {
            *slot = item;
        } else {
            self.items.push(item);
        }
        self.revision_counter = self.revision_counter.saturating_add(1);
    }

    pub fn approve_item_with_text(
        &mut self,
        id: Uuid,
        edited_text: Option<&str>,
    ) -> Result<PreferenceItem, PreferencesError> {
        let item = self
            .items
            .iter_mut()
            .find(|i| i.id == id)
            .ok_or_else(|| PreferencesError::NotFound(id.to_string()))?;
        if let Some(new_raw) = edited_text {
            let scrubbed = PrivacyShield::scrub_secrets(new_raw).0;
            let trimmed: String = scrubbed
                .replace("\r\n", "\n")
                .trim()
                .chars()
                .take(MAX_SHORT_PREFERENCE_CHARS)
                .collect();
            if trimmed.is_empty() {
                return Err(PreferencesError::EmptyText);
            }
            item.text = trimmed;
        }
        item.status = PreferenceStatus::Approved;
        item.enabled = true;
        item.updated_at = Utc::now();
        let out = item.clone();
        self.revision_counter = self.revision_counter.saturating_add(1);
        Ok(out)
    }

    pub fn set_item_enabled(&mut self, id: Uuid, enabled: bool) -> Result<(), PreferencesError> {
        let item = self
            .items
            .iter_mut()
            .find(|i| i.id == id)
            .ok_or_else(|| PreferencesError::NotFound(id.to_string()))?;
        item.enabled = enabled;
        item.updated_at = Utc::now();
        self.revision_counter = self.revision_counter.saturating_add(1);
        Ok(())
    }

    pub fn dismiss_item(&mut self, id: Uuid) -> Result<(), PreferencesError> {
        let item = self
            .items
            .iter_mut()
            .find(|i| i.id == id)
            .ok_or_else(|| PreferencesError::NotFound(id.to_string()))?;
        item.status = PreferenceStatus::Dismissed;
        item.enabled = false;
        item.updated_at = Utc::now();
        self.revision_counter = self.revision_counter.saturating_add(1);
        Ok(())
    }

    pub fn upsert_guide(&mut self, guide: PreferenceGuide) {
        if let Some(slot) = self.guides.iter_mut().find(|g| g.id == guide.id) {
            *slot = guide;
        } else {
            self.guides.push(guide);
        }
        self.revision_counter = self.revision_counter.saturating_add(1);
    }

    pub fn approve_guide(&mut self, id: &str) -> Result<(), PreferencesError> {
        let guide = self
            .guides
            .iter_mut()
            .find(|g| g.id == id)
            .ok_or_else(|| PreferencesError::NotFound(id.to_owned()))?;
        guide.status = PreferenceStatus::Approved;
        guide.enabled = true;
        guide.updated_at = Utc::now();
        self.revision_counter = self.revision_counter.saturating_add(1);
        Ok(())
    }

    pub fn dismiss_guide(&mut self, id: &str) -> Result<(), PreferencesError> {
        let guide = self
            .guides
            .iter_mut()
            .find(|g| g.id == id)
            .ok_or_else(|| PreferencesError::NotFound(id.to_owned()))?;
        guide.status = PreferenceStatus::Dismissed;
        guide.enabled = false;
        guide.updated_at = Utc::now();
        if self.active_agent_guide_id.as_deref() == Some(id) {
            self.active_agent_guide_id = None;
        }
        self.revision_counter = self.revision_counter.saturating_add(1);
        Ok(())
    }

    pub fn revoke_revision(&mut self, revision: impl Into<String>) {
        self.revoked_revisions.insert(revision.into());
        self.revision_counter = self.revision_counter.saturating_add(1);
    }
}
