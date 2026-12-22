//! Host-side Juniper Pottery offline fixture, two-tool embedded agent demo (`read_file` +
//! `propose_patch`), prompt capture, explicit Apply gate, and revocation handling.

use cloak_core::ai_profile::AiProfileCategory;
use cloak_preferences::{
    PreferenceItem, PreferenceScope, PreferenceSource, PreferencesDocument, PreferencesError,
    ResolveRequest, ResolvedPreferences, compose_agent_instructions_once,
    parse_cloak_guide_markdown, resolve_preferences, verify_agent_revision_active,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use uuid::Uuid;

const JUNIPER_TRUSTED_AGENT_INSTRUCTIONS: &str = concat!(
    "You are Cloak Agent running locally on this device.\n",
    "Allowed project tools: read_file, propose_patch only.\n",
    "You cannot write project files directly; only the user clicking Apply in Cloak writes a file."
);
pub const JUNIPER_DEFAULT_CANDIDATE_TEXT: &str = "Show the change first. Use everyday language.";
pub const JUNIPER_PLAIN_LANGUAGE_REPLY: &str = concat!(
    "The homepage says 10 am. The event notes say 2 pm. ",
    "I suggest changing the homepage to 2 pm."
);
pub const JUNIPER_DEFAULT_REPLY: &str = concat!(
    "Detected a schedule discrepancy between homepage.md (10 am) and event-notes.md (2 pm). ",
    "Review the proposed patch below before choosing Apply."
);
pub const JUNIPER_REVOKED_NOTICE: &str = "Changes apply to new conversations.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JuniperProjectFixture {
    pub project_name: String,
    pub homepage_md: String,
    pub event_notes_md: String,
}

impl Default for JuniperProjectFixture {
    fn default() -> Self {
        Self {
            project_name: "Juniper Pottery".into(),
            homepage_md:
                "# Juniper Pottery Open Studio\nSaturday wheel-throwing workshop starts at 10 am.\n"
                    .into(),
            event_notes_md: concat!(
                "# Saturday Event Notes\nUpdated workshop time: 2 pm.\n",
                "Customer RSVP list (project-only): Mara Ortiz, Devin Patel.\n"
            )
            .into(),
        }
    }
}

impl JuniperProjectFixture {
    fn homepage_sha256(&self) -> String {
        format!(
            "sha256:{}",
            hex::encode(Sha256::digest(self.homepage_md.as_bytes()))
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JuniperAgentRun {
    pub run_id: String,
    pub allowed_tools: Vec<String>,
    pub pinned_revision: String,
    pub preferences_used: ResolvedPreferences,
    pub captured_prompt: String,
    pub reply_text: String,
    pub target_file: String,
    pub proposed_diff: String,
    pub proposed_content: String,
    pub base_file_sha256: String,
    pub patch_applied: bool,
    pub patch_invalidated: bool,
    pub revoked: bool,
    pub notice: Option<String>,
}

pub fn seed_juniper_pottery_preferences() -> PreferencesDocument {
    let mut doc = PreferencesDocument::default();
    let src = PreferenceSource::SuggestedFromChat {
        conversation_label: "Juniper Pottery".into(),
    };
    if let Ok(c) = PreferenceItem::new_candidate(
        AiProfileCategory::HowIWork,
        JUNIPER_DEFAULT_CANDIDATE_TEXT,
        PreferenceScope::OnThisDeviceCloakAgent,
        src,
    ) {
        doc.add_or_update_item(c);
    }
    let md = concat!(
        "---\nwhen: \"editing homepage copy or customer announcements\"\n",
        "inline: \"Use plain everyday words and show before/after.\"\n---\n",
        "Lead with the exact wording mismatch and proposed change in plain everyday language.\n"
    );
    if let Ok(g) =
        parse_cloak_guide_markdown("writing", "Writing", md, Path::new("modules/writing.md"))
    {
        doc.upsert_guide(g);
    }
    doc
}

pub fn execute_juniper_pottery_check(
    doc: &PreferencesDocument,
    project: &JuniperProjectFixture,
    req: &ResolveRequest,
) -> Result<JuniperAgentRun, PreferencesError> {
    let resolved = resolve_preferences(doc, req)?;
    let captured_prompt = compose_agent_instructions_once(
        JUNIPER_TRUSTED_AGENT_INSTRUCTIONS,
        resolved.to_agent_session_payload().as_ref(),
    );
    let plain = resolved.selected_items.iter().any(|e| {
        let l = e.text.to_ascii_lowercase();
        l.contains("show the change first")
            || l.contains("everyday language")
            || e.id == "guide:writing"
    });
    let updated = project.homepage_md.contains("starts at 2 pm.");
    let reply = if updated {
        "The homepage already matches the event notes (2 pm). No edit needed."
    } else if plain {
        JUNIPER_PLAIN_LANGUAGE_REPLY
    } else {
        JUNIPER_DEFAULT_REPLY
    };
    let diff = if updated {
        "(no changes)"
    } else {
        concat!(
            "--- homepage.md\n+++ homepage.md\n",
            "-Saturday wheel-throwing workshop starts at 10 am.\n",
            "+Saturday wheel-throwing workshop starts at 2 pm."
        )
    };
    Ok(JuniperAgentRun {
        run_id: format!("juniper-run-{}", Uuid::new_v4().simple()),
        allowed_tools: vec!["read_file".into(), "propose_patch".into()],
        pinned_revision: resolved.revision.clone(),
        preferences_used: resolved,
        captured_prompt,
        reply_text: reply.into(),
        target_file: "homepage.md".into(),
        proposed_diff: diff.into(),
        proposed_content: project
            .homepage_md
            .replace("starts at 10 am.", "starts at 2 pm."),
        base_file_sha256: project.homepage_sha256(),
        patch_applied: false,
        patch_invalidated: false,
        revoked: false,
        notice: None,
    })
}

pub fn apply_juniper_run_patch(
    doc: &PreferencesDocument,
    project: &mut JuniperProjectFixture,
    run: &mut JuniperAgentRun,
    expected_revision: &str,
) -> Result<(), PreferencesError> {
    verify_agent_revision_active(doc, &run.pinned_revision)?;
    if run.revoked || run.patch_invalidated || run.pinned_revision != expected_revision {
        return Err(PreferencesError::RevisionRevoked);
    }
    if project.homepage_sha256() != run.base_file_sha256 {
        return Err(PreferencesError::SharePlanDigestMismatch);
    }
    project.homepage_md = run.proposed_content.clone();
    run.patch_applied = true;
    run.notice = Some("Applied reviewed patch to homepage.md.".into());
    Ok(())
}
