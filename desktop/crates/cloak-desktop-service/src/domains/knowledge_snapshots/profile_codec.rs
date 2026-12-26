//! Portable AI Profile, legacy Swift project, and Knowledge Snapshot JSON conversion helpers.

use std::collections::BTreeSet;

use chrono::{DateTime, TimeZone, Utc};
use cloak_core::ai_profile::{
    AiProfileCategory, AiProfileData, AiProfileEntry, AiProfileEntryStatus,
};
use cloak_core::library_archive::parse_project_route_flexible;
use cloak_core::projects::ProjectProfile;
use cloak_preferences::model::MAX_SHORT_PREFERENCE_CHARS;
use cloak_preferences::{
    GuideSource, PreferenceGuide, PreferenceItem, PreferenceScope, PreferenceSource,
    PreferenceStatus, PreferencesDocument,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use uuid::Uuid;

use super::KnowledgeRollbackPayload;
use super::storage_io::{clamp_chars, sha256_prefixed};

const APPLE_REFERENCE_DATE_OFFSET_SECS: f64 = 978_307_200.0;

pub(in crate::domains) fn to_apple_ref_secs(dt: DateTime<Utc>) -> f64 {
    dt.timestamp() as f64 + (dt.timestamp_subsec_nanos() as f64 / 1e9)
        - APPLE_REFERENCE_DATE_OFFSET_SECS
}

fn str_val<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

fn json_or_default<T: DeserializeOwned + Default>(p: &Value, key: &str) -> T {
    p.get(key)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

fn friendly_source_label(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "chatgpt" | "chatgpt_export" => "ChatGPT export".into(),
        "claude" | "claude_export" => "Claude export".into(),
        "memory" => "Local memory".into(),
        "voice" | "voice_note" | "voicenote" => "Voice note".into(),
        "private_inbox" | "privateinbox" | "inbox" => "Private Inbox".into(),
        other if !other.is_empty() => other.to_owned(),
        _ => "Backup".into(),
    }
}

pub(in crate::domains) fn map_pref_source_to_wire(source: &PreferenceSource) -> String {
    let PreferenceSource::SuggestedFromChat { conversation_label } = source else {
        return "manual".into();
    };
    let low = conversation_label.to_ascii_lowercase();
    for (needle, wire) in [
        ("chatgpt", "chatGPT"),
        ("claude", "claude"),
        ("inbox", "privateInbox"),
        ("memory", "memory"),
        ("voice", "voiceNote"),
    ] {
        if low.contains(needle) {
            return wire.into();
        }
    }
    "manual".into()
}

fn parse_category_flexible(raw: &str) -> Option<AiProfileCategory> {
    match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "about_me" | "aboutme" => Some(AiProfileCategory::AboutMe),
        "how_i_work" | "howiwork" => Some(AiProfileCategory::HowIWork),
        "my_projects" | "myprojects" => Some(AiProfileCategory::MyProjects),
        "what_ive_learned" | "what_i_ve_learned" | "what_ve_learned" => {
            Some(AiProfileCategory::WhatIveLearned)
        }
        "my_instructions" | "myinstructions" => Some(AiProfileCategory::MyInstructions),
        _ => None,
    }
}

pub(in crate::domains) fn infer_guide_category(guide: &PreferenceGuide) -> AiProfileCategory {
    AiProfileCategory::ALL
        .into_iter()
        .find(|c| guide.title.starts_with(c.title()))
        .unwrap_or(AiProfileCategory::HowIWork)
}

pub(in crate::domains) fn is_fresh_preferences_doc(doc: &PreferencesDocument) -> bool {
    let default = PreferencesDocument::default();
    doc.items.is_empty()
        && doc.guides.is_empty()
        && doc.revision_counter <= 1
        && doc.revoked_revisions.is_empty()
        && doc.imported_mac_items.is_empty()
        && doc.active_agent_guide_id.is_none()
        && doc.chat_personalization_enabled == default.chat_personalization_enabled
        && doc.agent_personalization_enabled == default.agent_personalization_enabled
        && doc.enabled_categories == default.enabled_categories
}

/// Applies explicit local safety overrides onto a restored `PreferencesDocument`:
/// - Fresh profiles adopt the backup's explicit chat/agent personalization flags.
/// - Non-fresh profiles retain explicit local OFF overrides (never silently re-enabling).
/// - Always unions `revoked_revisions` and `imported_mac_items` tombstones.
/// - Archive restores strip external app sharing approvals (`ShareableExternal`).
pub(in crate::domains) fn reconcile_restored_preferences(
    mut doc: PreferencesDocument,
    prev: &PreferencesDocument,
    strip_external_sharing: bool,
) -> PreferencesDocument {
    if !is_fresh_preferences_doc(prev) {
        doc.chat_personalization_enabled &= prev.chat_personalization_enabled;
        doc.agent_personalization_enabled &= prev.agent_personalization_enabled;
    }
    if !doc.agent_personalization_enabled {
        doc.active_agent_guide_id = None;
    }
    doc.revoked_revisions
        .extend(prev.revoked_revisions.iter().cloned());
    doc.imported_mac_items
        .extend(prev.imported_mac_items.iter().copied());
    if strip_external_sharing {
        for item in &mut doc.items {
            item.approved_share_targets.clear();
            item.scopes.remove(&PreferenceScope::ShareableExternal);
        }
        for guide in &mut doc.guides {
            guide.approved_share_targets.clear();
            guide.scopes.remove(&PreferenceScope::ShareableExternal);
        }
    }
    doc
}

fn push_profile_record(
    items: &mut Vec<PreferenceItem>,
    guides: &mut Vec<PreferenceGuide>,
    record: (Uuid, AiProfileCategory, String, PreferenceStatus, bool),
    meta: (PreferenceSource, DateTime<Utc>, DateTime<Utc>),
) {
    let (id, category, text, status, enabled) = record;
    let (source, created_at, updated_at) = meta;
    let scopes = BTreeSet::from([PreferenceScope::LocalChat]);
    if text.chars().count() <= MAX_SHORT_PREFERENCE_CHARS {
        items.push(PreferenceItem {
            id,
            category,
            text,
            status,
            enabled,
            scopes,
            source,
            approved_share_targets: BTreeSet::new(),
            created_at,
            updated_at,
        });
        return;
    }
    let preview: String = text
        .lines()
        .next()
        .unwrap_or(category.title())
        .chars()
        .take(48)
        .collect();
    guides.push(PreferenceGuide {
        id: format!("profile-long-{}", id.simple()),
        title: format!("{} · {preview}", category.title()),
        when: format!(
            "Saved {} entry ({} chars, preserved without truncation)",
            category.title(),
            text.chars().count()
        ),
        inline_hint: Some("Preserved whole across encrypted backups.".into()),
        body: text.clone(),
        status,
        enabled,
        scopes,
        approved_share_targets: BTreeSet::new(),
        source: GuideSource::LocalManual,
        body_sha256: sha256_prefixed(&text),
        references_excluded: false,
        updated_at,
    });
}

fn parse_record_source(rec: &Map<String, Value>, is_items: bool) -> PreferenceSource {
    let prov = is_items.then(|| rec.get("provenance")).flatten();
    let kind = prov
        .and_then(|p| p.get("kind").and_then(Value::as_str))
        .or_else(|| str_val(rec, "source"))
        .unwrap_or("manual");
    let title = prov
        .and_then(|p| p.get("sourceTitle").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if (kind.eq_ignore_ascii_case("manual") || kind.trim().is_empty()) && title.is_none() {
        return PreferenceSource::Manual;
    }
    let label = match title {
        Some(t) => format!("{} ({t})", friendly_source_label(kind)),
        None => friendly_source_label(kind),
    };
    PreferenceSource::SuggestedFromChat {
        conversation_label: label,
    }
}

fn parse_record_status(
    rec: &Map<String, Value>,
    id: Uuid,
    is_items: bool,
    explicit_disabled: Option<&BTreeSet<Uuid>>,
) -> (PreferenceStatus, bool) {
    let (status_keys, enabled_keys) = if is_items {
        (["reviewState", "status"], ["isEnabled", "enabled"])
    } else {
        (["status", "reviewState"], ["enabled", "isEnabled"])
    };
    let review = status_keys
        .into_iter()
        .find_map(|k| str_val(rec, k))
        .unwrap_or("approved");
    let enabled_flag = enabled_keys
        .into_iter()
        .find_map(|k| rec.get(k).and_then(Value::as_bool))
        .unwrap_or(true);
    if review.eq_ignore_ascii_case("dismissed") {
        return (PreferenceStatus::Dismissed, false);
    }
    let is_pending = review.eq_ignore_ascii_case("pending");
    if is_items {
        if is_pending {
            (PreferenceStatus::Pending, enabled_flag)
        } else {
            let dis = explicit_disabled.map_or(!enabled_flag, |set| set.contains(&id));
            (PreferenceStatus::Approved, !dis)
        }
    } else if explicit_disabled.is_some_and(|set| set.contains(&id))
        || (!is_pending && !enabled_flag)
    {
        (PreferenceStatus::Approved, false)
    } else if is_pending {
        (PreferenceStatus::Pending, enabled_flag)
    } else {
        (PreferenceStatus::Approved, true)
    }
}

fn parse_enabled_categories(
    obj: &Map<String, Value>,
) -> Result<BTreeSet<AiProfileCategory>, String> {
    let Some(v) = obj.get("enabledCategories") else {
        return Ok(AiProfileCategory::ALL.into_iter().collect());
    };
    let arr = v
        .as_array()
        .ok_or("Invalid enabledCategories in profile: expected an array.")?;
    let mut set = BTreeSet::new();
    for entry in arr {
        let raw = entry
            .as_str()
            .ok_or("Invalid enabledCategories entry in profile: expected a string.")?;
        if let Some(cat) = parse_category_flexible(raw) {
            set.insert(cat);
        }
    }
    Ok(set)
}

/// Decodes either 0.11.12 `PortableAIProfile` JSON (`items` with `approved`/`pending`/`dismissed`
/// and `isEnabled`) or Rust `AiProfileData` JSON (`entries` + `disabledEntryIds`), retaining
/// approved, disabled, pending, and dismissed preferences losslessly.
pub(in crate::domains) fn decode_portable_profile_to_preferences(
    prof_val: &Value,
    prev: &PreferencesDocument,
) -> Result<PreferencesDocument, String> {
    let Some(obj) = prof_val.as_object() else {
        return Err("Profile data inside backup/snapshot is not a JSON object.".into());
    };
    let has_explicit_cats = obj.contains_key("enabledCategories");
    let mut enabled_categories = parse_enabled_categories(obj)?;
    let explicit_disabled: Option<BTreeSet<Uuid>> = obj
        .get("disabledEntryIds")
        .map(|v| {
            serde_json::from_value(v.clone())
                .map_err(|e| format!("Invalid disabledEntryIds in profile: {e}"))
        })
        .transpose()?;

    let items_arr = obj.get("items").and_then(Value::as_array);
    let entries_arr = obj.get("entries").and_then(Value::as_array);
    let (arr, is_items) = match (
        items_arr.filter(|a| !a.is_empty() || entries_arr.is_none()),
        entries_arr,
    ) {
        (Some(a), _) => (a, true),
        (None, Some(a)) => (a, false),
        (None, None) => {
            return Err("Profile JSON is missing both 'items' and 'entries' arrays.".into());
        }
    };

    let (mut items, mut guides) = (Vec::new(), Vec::new());
    for raw in arr {
        let Some(rec) = raw.as_object() else { continue };
        let text = str_val(rec, "text").unwrap_or("").trim();
        let Some(category) = str_val(rec, "category").and_then(parse_category_flexible) else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let id = str_val(rec, "id")
            .and_then(|s| Uuid::parse_str(s).ok())
            .unwrap_or_else(Uuid::new_v4);
        let (status, enabled) = parse_record_status(rec, id, is_items, explicit_disabled.as_ref());
        if is_items && status == PreferenceStatus::Approved && enabled && !has_explicit_cats {
            enabled_categories.insert(category);
        }
        let created_at = parse_flexible_datetime(rec.get("createdAt"));
        let updated_at = rec
            .get("updatedAt")
            .map(|v| parse_flexible_datetime(Some(v)))
            .unwrap_or(created_at);
        push_profile_record(
            &mut items,
            &mut guides,
            (id, category, clamp_chars(text, 1_200), status, enabled),
            (parse_record_source(rec, is_items), created_at, updated_at),
        );
    }

    if enabled_categories.is_empty() && !has_explicit_cats {
        enabled_categories = prev.enabled_categories.clone();
    }
    // 0.11.12 portable profiles do not record `localUseAIProfile`; keep personalization off on
    // fresh profiles rather than implicitly activating restored items in prompts.
    let fresh = is_fresh_preferences_doc(prev);
    Ok(PreferencesDocument {
        schema_version: prev.schema_version.max(1),
        chat_personalization_enabled: !fresh && prev.chat_personalization_enabled,
        agent_personalization_enabled: !fresh && prev.agent_personalization_enabled,
        enabled_categories,
        items,
        guides,
        active_agent_guide_id: None,
        revision_counter: prev.revision_counter.saturating_add(1),
        revoked_revisions: prev.revoked_revisions.clone(),
        imported_mac_items: prev.imported_mac_items.clone(),
    })
}

fn push_ai_profile_entry(
    entries: &mut Vec<AiProfileEntry>,
    disabled_ids: &mut BTreeSet<Uuid>,
    record: (Uuid, AiProfileCategory, &str, PreferenceStatus, bool),
    source: String,
    timestamps: (DateTime<Utc>, DateTime<Utc>),
) {
    let (id, category, text, status, enabled) = record;
    let (created_at, updated_at) = timestamps;
    let entry_status = match status {
        PreferenceStatus::Approved => AiProfileEntryStatus::Approved,
        PreferenceStatus::Pending => AiProfileEntryStatus::Pending,
        PreferenceStatus::Dismissed => return,
    };
    if status == PreferenceStatus::Approved && !enabled {
        disabled_ids.insert(id);
    }
    entries.push(AiProfileEntry {
        id,
        category,
        text: clamp_chars(text, 1_200),
        status: entry_status,
        source,
        created_at,
        updated_at,
    });
}

pub(in crate::domains) fn preferences_doc_to_ai_profile(
    doc: &PreferencesDocument,
) -> AiProfileData {
    let mut entries = Vec::new();
    let mut disabled_entry_ids = BTreeSet::new();
    for item in &doc.items {
        push_ai_profile_entry(
            &mut entries,
            &mut disabled_entry_ids,
            (
                item.id,
                item.category,
                &item.text,
                item.status,
                item.enabled,
            ),
            map_pref_source_to_wire(&item.source),
            (item.created_at, item.updated_at),
        );
    }
    for guide in &doc.guides {
        let Some(hex_id) = guide.id.strip_prefix("profile-long-") else {
            continue;
        };
        let id = Uuid::parse_str(hex_id).unwrap_or_else(|_| Uuid::new_v4());
        push_ai_profile_entry(
            &mut entries,
            &mut disabled_entry_ids,
            (
                id,
                infer_guide_category(guide),
                &guide.body,
                guide.status,
                guide.enabled,
            ),
            "manual".into(),
            (guide.updated_at, guide.updated_at),
        );
    }
    AiProfileData {
        enabled_categories: doc.enabled_categories.clone(),
        entries,
        disabled_entry_ids,
    }
}

fn parse_flexible_datetime(val: Option<&Value>) -> DateTime<Utc> {
    let Some(v) = val else {
        return Utc::now();
    };
    if let Some(dt) = v
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
    {
        return dt.with_timezone(&Utc);
    }
    if let Some(apple_secs) = v.as_f64().filter(|s| s.is_finite()) {
        let unix = apple_secs + APPLE_REFERENCE_DATE_OFFSET_SECS;
        let nanos = ((unix - unix.floor()) * 1_000_000_000.0).clamp(0.0, 999_999_999.0) as u32;
        if let Some(dt) = Utc.timestamp_opt(unix.floor() as i64, nanos).single() {
            return dt;
        }
    }
    Utc::now()
}

fn str_vec_field(p: &Value, key: &str) -> Vec<String> {
    p.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_legacy_swift_projects(arr: &[Value]) -> Vec<ProjectProfile> {
    fn str_f<'a>(p: &'a Value, k: &str) -> &'a str {
        p.get(k).and_then(Value::as_str).unwrap_or("")
    }
    arr.iter()
        .filter_map(|p| {
            if let Ok(native) = serde_json::from_value::<ProjectProfile>(p.clone()) {
                let norm = native.normalized();
                return (!norm.name.is_empty()).then_some(norm);
            }
            let name = str_f(p, "name").trim().to_owned();
            if name.is_empty() {
                return None;
            }
            let id = Uuid::parse_str(str_f(p, "id")).unwrap_or_else(|_| Uuid::new_v4());
            Some(
                ProjectProfile {
                    id,
                    name,
                    approved_folders: str_vec_field(p, "approvedFolders"),
                    private_terms: str_f(p, "privateTerms").into(),
                    route: parse_project_route_flexible(p.get("route").and_then(Value::as_str)),
                    door_model_override: str_f(p, "doorModelOverride").into(),
                    local_notes: str_f(p, "localNotes").into(),
                    escalation_policy: json_or_default(p, "escalationPolicy"),
                    allowed_providers: json_or_default(p, "allowedProviders"),
                    allowed_hosts: str_vec_field(p, "allowedHosts"),
                    retention_requirement: json_or_default(p, "retentionRequirement"),
                    max_task_cost_micro_usd: p.get("maxTaskCostMicroUsd").and_then(Value::as_u64),
                    pinned_model_ids: json_or_default(p, "pinnedModelIds"),
                    created_at: parse_flexible_datetime(p.get("createdAt")),
                    updated_at: parse_flexible_datetime(p.get("updatedAt")),
                }
                .normalized(),
            )
        })
        .collect()
}

pub(super) enum DecodedSnapshot {
    Full(Box<KnowledgeRollbackPayload>),
    LegacyPreferencesOnly(Box<PreferencesDocument>),
}

pub(super) fn decode_snapshot_payload(
    payload_utf8: &str,
    current_prefs: &PreferencesDocument,
) -> Result<DecodedSnapshot, String> {
    if let Ok(full) = serde_json::from_str::<KnowledgeRollbackPayload>(payload_utf8) {
        return Ok(DecodedSnapshot::Full(Box::new(full)));
    }
    let val: Value = serde_json::from_str(payload_utf8)
        .map_err(|e| format!("Saved snapshot JSON could not be parsed: {e}"))?;
    if let Some(obj) = val.as_object()
        && obj.contains_key("profile")
        && (obj.contains_key("userMemory") || obj.contains_key("projects"))
    {
        let preferences = match obj.get("profile") {
            Some(prof_val) => decode_portable_profile_to_preferences(prof_val, current_prefs)?,
            None => current_prefs.clone(),
        };
        let ai_profile = preferences_doc_to_ai_profile(&preferences);
        let projects = obj
            .get("projects")
            .and_then(Value::as_array)
            .map(|a| parse_legacy_swift_projects(a))
            .unwrap_or_default();
        let active_project_id = str_val(obj, "activeProjectID")
            .or_else(|| str_val(obj, "activeProjectId"))
            .and_then(|s| Uuid::parse_str(s).ok());
        return Ok(DecodedSnapshot::Full(Box::new(KnowledgeRollbackPayload {
            schema_version: 2,
            preferences,
            ai_profile,
            user_memory: str_val(obj, "userMemory").unwrap_or("").to_owned(),
            notes_memory: str_val(obj, "notesMemory").unwrap_or("").to_owned(),
            projects,
            active_project_id,
        })));
    }
    if let Ok(prefs) = serde_json::from_value::<PreferencesDocument>(val) {
        return Ok(DecodedSnapshot::LegacyPreferencesOnly(Box::new(prefs)));
    }
    Err("Unrecognized snapshot format; existing workspace data was left untouched.".into())
}
