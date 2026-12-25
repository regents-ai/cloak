//! Saved project profiles (`CloakChat/ProjectProfile.swift`, plan row 25).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::provider_registry::ProviderId;
use crate::security_profile::DoorRoute;
use crate::task_grant::{EscalationPolicy, RetentionRequirement};

/// Maximum character length kept for a project's display name.
pub const PROJECT_NAME_LIMIT: usize = 80;

/// Maximum character length kept for a project's local-only notes.
pub const PROJECT_LOCAL_NOTES_LIMIT: usize = 1_500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProjectRoutePreference {
    #[default]
    KeepCurrent,
    Local, Near, Venice, Tempo, Surplus, BoundlessX402, BoundlessKey, Zkapi,
    PrimeInference, OpenRouter, Engy, DeepInfra, AkashMl, Malibu, Antseed, Chutes,
    OpenGradientPrivate, OpenGradientVerified, Phala, Pearl, Blackthorn, Gray, Dolphin, Fireworks,
    Lutheos, Morph, Fluence,
    #[serde(rename = "offrouter", alias = "offRouter", alias = "off_router")]
    OffRouter,
}

impl ProjectRoutePreference {
    pub fn door_route(self) -> Option<DoorRoute> {
        Some(match self {
            Self::KeepCurrent => return None,
            Self::Local => DoorRoute::Local, Self::Near => DoorRoute::Near, Self::Venice => DoorRoute::Venice,
            Self::Tempo => DoorRoute::Tempo, Self::Surplus => DoorRoute::Surplus,
            Self::BoundlessX402 => DoorRoute::BoundlessX402,
            Self::BoundlessKey => DoorRoute::BoundlessKey,
            Self::Zkapi => DoorRoute::Zkapi,
            Self::PrimeInference => DoorRoute::PrimeInference, Self::OpenRouter => DoorRoute::OpenRouter,
            Self::Engy => DoorRoute::Engy, Self::DeepInfra => DoorRoute::DeepInfra,
            Self::AkashMl => DoorRoute::AkashMl,
            Self::Malibu => DoorRoute::Malibu,
            Self::Antseed => DoorRoute::Antseed,
            Self::Chutes => DoorRoute::Chutes,
            Self::OpenGradientPrivate => DoorRoute::OpenGradientPrivate,
            Self::OpenGradientVerified => DoorRoute::OpenGradientVerified, Self::Phala => DoorRoute::Phala, Self::Pearl => DoorRoute::Pearl,
            Self::Blackthorn => DoorRoute::Blackthorn,
            Self::Gray => DoorRoute::Gray,
            Self::Dolphin => DoorRoute::Dolphin,
            Self::Fireworks => DoorRoute::Fireworks,
            Self::Lutheos => DoorRoute::Lutheos,
            Self::Morph => DoorRoute::Morph,
            Self::Fluence => DoorRoute::Fluence,
            Self::OffRouter => DoorRoute::OffRouter,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectProfile {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub approved_folders: Vec<String>,
    #[serde(default)]
    pub private_terms: String,
    #[serde(default)]
    pub route: ProjectRoutePreference,
    #[serde(default)]
    pub door_model_override: String,
    #[serde(default)]
    pub local_notes: String,
    #[serde(default)]
    pub escalation_policy: EscalationPolicy,
    #[serde(default)]
    pub allowed_providers: Vec<ProviderId>,
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    #[serde(default)]
    pub retention_requirement: RetentionRequirement,
    #[serde(default)]
    pub max_task_cost_micro_usd: Option<u64>,
    #[serde(default)]
    pub pinned_model_ids: BTreeMap<String, String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl ProjectProfile {
    pub fn normalized(mut self) -> Self {
        self.name = self.name.trim().chars().take(PROJECT_NAME_LIMIT).collect();
        let mut seen = Vec::new();
        for folder in self.approved_folders {
            let trimmed = folder.trim().to_string();
            if !trimmed.is_empty() && !seen.contains(&trimmed) { seen.push(trimmed); }
        }
        self.approved_folders = seen;
        self.private_terms = self.private_terms.trim().into();
        self.door_model_override = self.door_model_override.trim().into();
        self.local_notes = self.local_notes.trim().chars().take(PROJECT_LOCAL_NOTES_LIMIT).collect();
        self
    }

    pub fn local_context_block(&self) -> Option<String> {
        let trimmed = self.local_notes.trim();
        (!trimmed.is_empty()).then(|| format!("[Project Profile: {}]\n{trimmed}", self.name))
    }
}

pub fn merged_private_terms_raw(global_terms: &str, project: Option<&ProjectProfile>) -> String {
    match (global_terms.trim(), project.map_or("", |p| p.private_terms.trim())) {
        ("", "") => String::new(),
        (g, "") => g.into(),
        ("", p) => p.into(),
        (g, p) => format!("{g}\n{p}"),
    }
}

pub fn effective_door_model(global_door_model: &str, project: Option<&ProjectProfile>) -> String {
    project
        .map(|p| p.door_model_override.trim())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| global_door_model.trim())
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_normalizes_notes_and_merges_private_terms() {
        let now = Utc::now();
        let profile = ProjectProfile {
            id: Uuid::new_v4(), name: "  Apollo  ".into(),
            approved_folders: vec!["/docs".into(), "/docs".into(), " ".into()],
            private_terms: "ProjectX, AcmeCorp".into(), route: ProjectRoutePreference::Near,
            door_model_override: " qwen3 ".into(), local_notes: "a".repeat(PROJECT_LOCAL_NOTES_LIMIT + 100),
            escalation_policy: EscalationPolicy::AskBeforeCloud, allowed_providers: vec![], allowed_hosts: vec![],
            retention_requirement: RetentionRequirement::Any, max_task_cost_micro_usd: None, pinned_model_ids: BTreeMap::new(),
            created_at: now, updated_at: now,
        }.normalized();
        assert_eq!((profile.name.as_str(), profile.door_model_override.as_str(), profile.local_notes.chars().count()), ("Apollo", "qwen3", PROJECT_LOCAL_NOTES_LIMIT));
        assert_eq!(profile.approved_folders, vec!["/docs"]);
        assert_eq!(merged_private_terms_raw("Mira Vale", Some(&profile)), "Mira Vale\nProjectX, AcmeCorp");
        assert_eq!(effective_door_model("fallback", Some(&profile)), "qwen3");
        assert!(profile.local_context_block().unwrap().starts_with("[Project Profile: Apollo]\n"));
    }
}
