//! Editable preferences for the isolated fixture profile.

use cloak_core::ai_profile::AiProfileCategory;
use cloak_preferences::{
    PreferenceItem, PreferenceScope, PreferenceSource, PreferencesDocument,
    parse_cloak_guide_markdown,
};
use std::path::Path;

pub(crate) fn fixture_preferences() -> PreferencesDocument {
    let mut doc = PreferencesDocument::default();
    let src = PreferenceSource::SuggestedFromChat {
        conversation_label: "Local editing".into(),
    };
    if let Ok(c) = PreferenceItem::new_candidate(
        AiProfileCategory::HowIWork,
        "Show the change first. Use everyday language.",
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
