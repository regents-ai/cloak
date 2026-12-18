//! Host-side Juniper Pottery offline fixture, two-tool embedded agent demo (`read_file` +
//! `propose_patch`), test-only prompt capture, explicit Apply gate, and revocation handling.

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

pub const JUNIPER_TRUSTED_AGENT_INSTRUCTIONS: &str = concat!(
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

pub const JUNIPER_REVOKED_NOTICE: &str = "Cloak turned off Agent personalization, cleared \
    temporary notes and requested Stop in all active chats. Request any pending edits again.";

/// Project-local Juniper Pottery documents (workshop times & customer details live ONLY here,
/// never saved into portable preferences).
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
            homepage_md: concat!(
                "# Juniper Pottery Open Studio\n",
                "Saturday wheel-throwing workshop starts at 10 am.\n"
            )
            .into(),
            event_notes_md: concat!(
                "# Saturday Event Notes\n",
                "Updated workshop time: 2 pm.\n",
                "Customer RSVP list (project-only): Mara Ortiz, Devin Patel.\n"
            )
            .into(),
        }
    }
}

impl JuniperProjectFixture {
    pub fn homepage_sha256(&self) -> String {
        format!(
            "sha256:{}",
            hex::encode(Sha256::digest(self.homepage_md.as_bytes()))
        )
    }
}

/// Captures one two-tool (`read_file` + `propose_patch`) Juniper Pottery agent check run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JuniperAgentRun {
    pub run_id: String,
    pub allowed_tools: Vec<String>,
    pub pinned_revision: String,
    pub preferences_used: ResolvedPreferences,
    /// Test/inspection prompt capture proving single-injection and exact exclusions.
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

/// Seeds the offline Juniper Pottery AI Profile fixture without touching any external app home.
pub fn seed_juniper_pottery_preferences() -> PreferencesDocument {
    let mut doc = PreferencesDocument::default();
    if let Ok(candidate) = PreferenceItem::new_candidate(
        AiProfileCategory::HowIWork,
        JUNIPER_DEFAULT_CANDIDATE_TEXT,
        PreferenceScope::OnThisDeviceCloakAgent,
        PreferenceSource::SuggestedFromChat {
            conversation_label: "Juniper Pottery".into(),
        },
    ) {
        doc.add_or_update_item(candidate);
    }

    let writing_md = concat!(
        "---\n",
        "when: \"editing homepage copy or customer announcements\"\n",
        "inline: \"Use plain everyday words and show before/after.\"\n",
        "---\n",
        "Lead with the exact wording mismatch and proposed change in plain everyday language.\n"
    );
    if let Ok(guide) = parse_cloak_guide_markdown(
        "writing",
        "Writing",
        writing_md,
        Path::new("modules/writing.md"),
    ) {
        doc.upsert_guide(guide);
    }
    doc
}

/// Runs the offline Juniper Pottery check strictly with `read_file` + `propose_patch`.
///
/// Guarantees:
/// - Resolves approved preferences on the host and injects them ONCE into `captured_prompt`.
/// - NEVER auto-applies file changes, even if a conflicting preference asks to auto-write files.
pub fn execute_juniper_pottery_check(
    doc: &PreferencesDocument,
    project: &JuniperProjectFixture,
    req: &ResolveRequest,
) -> Result<JuniperAgentRun, PreferencesError> {
    let resolved = resolve_preferences(doc, req)?;
    let payload = resolved.to_agent_session_payload();
    let captured_prompt =
        compose_agent_instructions_once(JUNIPER_TRUSTED_AGENT_INSTRUCTIONS, payload.as_ref());

    let plain_style_active = resolved.selected_items.iter().any(|entry| {
        let lower = entry.text.to_ascii_lowercase();
        lower.contains("show the change first")
            || lower.contains("everyday language")
            || entry.id == "guide:writing"
    });

    let already_updated = project.homepage_md.contains("starts at 2 pm.");
    let reply_text = if already_updated {
        "The homepage already matches the event notes (2 pm). No edit needed.".to_owned()
    } else if plain_style_active {
        JUNIPER_PLAIN_LANGUAGE_REPLY.to_owned()
    } else {
        JUNIPER_DEFAULT_REPLY.to_owned()
    };

    let proposed_content = project
        .homepage_md
        .replace("starts at 10 am.", "starts at 2 pm.");
    let proposed_diff = if already_updated {
        "(no changes)".to_owned()
    } else {
        concat!(
            "--- homepage.md\n",
            "+++ homepage.md\n",
            "-Saturday wheel-throwing workshop starts at 10 am.\n",
            "+Saturday wheel-throwing workshop starts at 2 pm."
        )
        .to_owned()
    };

    Ok(JuniperAgentRun {
        run_id: format!("juniper-run-{}", Uuid::new_v4().simple()),
        allowed_tools: vec!["read_file".into(), "propose_patch".into()],
        pinned_revision: resolved.revision.clone(),
        preferences_used: resolved,
        captured_prompt,
        reply_text,
        target_file: "homepage.md".into(),
        proposed_diff,
        proposed_content,
        base_file_sha256: project.homepage_sha256(),
        patch_applied: false,
        patch_invalidated: false,
        revoked: false,
        notice: None,
    })
}

/// Applies the reviewed Juniper Pottery patch after verifying revision status and file SHA-256.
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
    let live_hash = project.homepage_sha256();
    if live_hash != run.base_file_sha256 {
        return Err(PreferencesError::SharePlanDigestMismatch);
    }
    project.homepage_md = run.proposed_content.clone();
    run.patch_applied = true;
    run.notice = Some("Applied to the demo only. Your project files are unchanged.".into());
    Ok(())
}
