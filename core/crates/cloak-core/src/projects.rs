//! Saved project profiles (`CloakChat/ProjectProfile.swift`, plan row 25).
//!
//! A project scopes Local AI approved folders and local project notes strictly
//! on this PC, adds project-specific private words to Privacy Shield, and can
//! set a preferred route or Connected Apps model override.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::security_profile::DoorRoute;

/// Maximum character length kept for a project's local-only notes (`ProjectProfile.localNotesLimit`).
pub const PROJECT_LOCAL_NOTES_LIMIT: usize = 1_500;

/// Route preference saved on a project profile (`ProjectProfile.RoutePreference`).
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

/// One saved project profile (`CloakChat/ProjectProfile.swift`).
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
    /// Normalizes name, deduplicates folder paths, and clamps `local_notes` to 1,500 chars.
    pub fn normalized(mut self) -> Self {
        self.name = self.name.trim().to_string();
        let mut seen = Vec::new();
        for folder in self.approved_folders {
            let trimmed = folder.trim().to_string();
            if !trimmed.is_empty() && !seen.contains(&trimmed) {
                seen.push(trimmed);
            }
        }
        self.approved_folders = seen;
        self.private_terms = self.private_terms.trim().to_string();
        self.door_model_override = self.door_model_override.trim().to_string();
        self.local_notes = self
            .local_notes
            .trim()
            .chars()
            .take(PROJECT_LOCAL_NOTES_LIMIT)
            .collect();
        self
    }

    /// Context block injected strictly into Local AI turns (never cloud turns).
    pub fn local_context_block(&self) -> Option<String> {
        let trimmed = self.local_notes.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(format!("[Project Profile: {}]\n{trimmed}", self.name))
    }
}

/// Merges global private words with a project's private terms (`ProjectProfileResolver.mergedPrivateTermsRaw`).
pub fn merged_private_terms_raw(global_terms: &str, project: Option<&ProjectProfile>) -> String {
    let g = global_terms.trim();
    let p = project.map(|proj| proj.private_terms.trim()).unwrap_or("");
    match (g.is_empty(), p.is_empty()) {
        (true, true) => String::new(),
        (false, true) => g.to_string(),
        (true, false) => p.to_string(),
        (false, false) => format!("{g}\n{p}"),
    }
}

/// Resolves effective door model override: active project's override wins when non-blank.
pub fn effective_door_model(global_door_model: &str, project: Option<&ProjectProfile>) -> String {
    if let Some(model) = project
        .map(|p| p.door_model_override.trim())
        .filter(|m| !m.is_empty())
    {
        return model.to_string();
    }
    global_door_model.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_normalizes_notes_and_merges_private_terms() {
        let now = Utc::now();
        let profile = ProjectProfile {
            id: Uuid::new_v4(),
            name: "  Apollo  ".to_string(),
            approved_folders: vec!["/docs".into(), "/docs".into(), " ".into()],
            private_terms: "ProjectX, AcmeCorp".to_string(),
            route: ProjectRoutePreference::Near,
            door_model_override: " qwen3 ".to_string(),
            local_notes: "a".repeat(PROJECT_LOCAL_NOTES_LIMIT + 100),
            created_at: now,
            updated_at: now,
        }
        .normalized();

        assert_eq!(profile.name, "Apollo");
        assert_eq!(profile.approved_folders, vec!["/docs"]);
        assert_eq!(profile.door_model_override, "qwen3");
        assert_eq!(profile.local_notes.chars().count(), PROJECT_LOCAL_NOTES_LIMIT);
        assert_eq!(
            merged_private_terms_raw("Mira Vale", Some(&profile)),
            "Mira Vale\nProjectX, AcmeCorp"
        );
        assert_eq!(effective_door_model("fallback", Some(&profile)), "qwen3");
        assert!(profile
            .local_context_block()
            .unwrap()
            .starts_with("[Project Profile: Apollo]\n"));
    }
}
