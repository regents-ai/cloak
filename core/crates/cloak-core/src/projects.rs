//! Saved project profiles (`CloakChat/ProjectProfile.swift`, plan row 25).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::security_profile::DoorRoute;

/// Maximum character length kept for a project's local-only notes.
pub const PROJECT_LOCAL_NOTES_LIMIT: usize = 1_500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProjectRoutePreference {
    #[default]
    KeepCurrent,
    Local,
    Near,
    Venice,
    Tempo,
    Surplus,
    Zkapi,
}

impl ProjectRoutePreference {
    pub fn door_route(self) -> Option<DoorRoute> {
        match self {
            Self::KeepCurrent => None,
            Self::Local => Some(DoorRoute::Local),
            Self::Near => Some(DoorRoute::Near),
            Self::Venice => Some(DoorRoute::Venice),
            Self::Tempo => Some(DoorRoute::Tempo),
            Self::Surplus => Some(DoorRoute::Surplus),
            Self::Zkapi => Some(DoorRoute::Zkapi),
        }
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
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl ProjectProfile {
    pub fn normalized(mut self) -> Self {
        self.name = self.name.trim().into();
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
            created_at: now, updated_at: now,
        }.normalized();
        assert_eq!((profile.name.as_str(), profile.door_model_override.as_str(), profile.local_notes.chars().count()), ("Apollo", "qwen3", PROJECT_LOCAL_NOTES_LIMIT));
        assert_eq!(profile.approved_folders, vec!["/docs"]);
        assert_eq!(merged_private_terms_raw("Mira Vale", Some(&profile)), "Mira Vale\nProjectX, AcmeCorp");
        assert_eq!(effective_door_model("fallback", Some(&profile)), "qwen3");
        assert!(profile.local_context_block().unwrap().starts_with("[Project Profile: Apollo]\n"));
    }
}
