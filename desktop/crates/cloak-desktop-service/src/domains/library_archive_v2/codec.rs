//! Archive envelope reading, recipe validation, and v2 intelligence payload helpers.

use std::collections::BTreeSet;
use std::path::Path;

use chrono::{DateTime, Utc};
use cloak_core::storage::{read_bounded_regular_file_if_present, reject_symlink_path};
use cloak_preferences::{PreferenceStatus, PreferencesDocument};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domains::host_fs_ops::reject_windows_reparse_points;
use crate::domains::knowledge_snapshots::profile_codec::{
    decode_portable_profile_to_preferences, infer_guide_category, map_pref_source_to_wire,
    reconcile_restored_preferences, to_apple_ref_secs,
};
use crate::domains::knowledge_snapshots::storage_io::sha256_hex;
use crate::domains::kv_cache::{BUILTIN_RENEWAL_RECIPE_ID, DocumentRecipe};

const MAX_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;

pub(super) fn prefs_status_counts(doc: &PreferencesDocument) -> (usize, usize, usize, usize) {
    let (mut approved, mut pending, mut disabled, mut dismissed) = (0, 0, 0, 0);
    let statuses = doc
        .items
        .iter()
        .map(|i| (i.status, i.enabled))
        .chain(doc.guides.iter().map(|g| (g.status, g.enabled)));
    for (status, enabled) in statuses {
        match status {
            PreferenceStatus::Approved if enabled => approved += 1,
            PreferenceStatus::Approved => disabled += 1,
            PreferenceStatus::Pending => pending += 1,
            PreferenceStatus::Dismissed => dismissed += 1,
        }
    }
    (approved, pending, disabled, dismissed)
}

pub(super) fn extract_raw_v2_profile(
    intel_val: Option<&Value>,
    prev: &PreferencesDocument,
) -> Result<PreferencesDocument, String> {
    if let Some(raw_doc) = intel_val.and_then(|v| v.get("preferencesDocument"))
        && let Ok(doc) = serde_json::from_value::<PreferencesDocument>(raw_doc.clone())
    {
        return Ok(reconcile_restored_preferences(doc, prev, true));
    }
    match intel_val.and_then(|v| v.get("profile")) {
        Some(prof_val) => decode_portable_profile_to_preferences(prof_val, prev),
        None => Ok(prev.clone()),
    }
}

/// Returns `Some(active_id_opt)` when the archive explicitly records active-project selection
/// (`activeProjectId` / `activeProjectID`), or `None` when absent (1772 archives).
pub(super) fn extract_raw_v2_active_project(intel_val: Option<&Value>) -> Option<Option<Uuid>> {
    let obj = intel_val?.as_object()?;
    let val = obj
        .get("activeProjectId")
        .or_else(|| obj.get("activeProjectID"))?;
    if val.is_null() {
        return Some(None);
    }
    val.as_str().and_then(|s| Uuid::parse_str(s).ok()).map(Some)
}

fn dismissed_mac_item_json(
    id: Uuid,
    category: &str,
    text: &str,
    source_kind: &str,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
) -> Value {
    json!({
        "id": id.to_string().to_uppercase(),
        "category": category,
        "text": text,
        "isEnabled": false,
        "reviewState": "dismissed",
        "provenance": {
            "kind": source_kind,
            "sourceTitle": Value::Null,
            "sourceDate": Value::Null,
            "quote": Value::Null,
            "flags": []
        },
        "createdAt": to_apple_ref_secs(created_at),
        "updatedAt": to_apple_ref_secs(updated_at),
    })
}

pub(super) fn append_dismissed_items_for_mac(intel_val: &mut Value, prefs: &PreferencesDocument) {
    let Some(items) = intel_val
        .get_mut("profile")
        .and_then(|p| p.get_mut("items"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for item in prefs
        .items
        .iter()
        .filter(|i| i.status == PreferenceStatus::Dismissed)
    {
        let src = map_pref_source_to_wire(&item.source);
        items.push(dismissed_mac_item_json(
            item.id,
            item.category.as_str(),
            &item.text,
            &src,
            item.created_at,
            item.updated_at,
        ));
    }
    for guide in prefs
        .guides
        .iter()
        .filter(|g| g.id.starts_with("profile-long-") && g.status == PreferenceStatus::Dismissed)
    {
        let id = guide
            .id
            .strip_prefix("profile-long-")
            .and_then(|hex_id| Uuid::parse_str(hex_id).ok())
            .unwrap_or_else(Uuid::new_v4);
        items.push(dismissed_mac_item_json(
            id,
            infer_guide_category(guide).as_str(),
            &guide.body,
            "manual",
            guide.updated_at,
            guide.updated_at,
        ));
    }
}

fn parse_single_recipe(val: &Value) -> Result<DocumentRecipe, String> {
    let title = val
        .get("title")
        .and_then(Value::as_str)
        .ok_or("Archive contains a recipe without a title.")?;
    let phrases: Vec<String> = val
        .get("phrases")
        .and_then(Value::as_array)
        .ok_or("Archive contains a recipe without search phrases.")?
        .iter()
        .filter_map(|p| p.as_str().map(str::to_owned))
        .collect();
    DocumentRecipe::validate(title, phrases)
}

pub(super) fn collect_recipes(raw: &[Value], strict: bool) -> Result<Vec<DocumentRecipe>, String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for val in raw {
        let rec = match parse_single_recipe(val) {
            Ok(rec) => rec,
            Err(err) if strict => return Err(err),
            Err(_) => continue,
        };
        if rec.id != BUILTIN_RENEWAL_RECIPE_ID && seen.insert(rec.id.clone()) {
            out.push(rec);
        }
    }
    Ok(out)
}

pub(super) fn read_archive_bytes_verified(
    archive_path: &Path,
) -> Result<(Vec<u8>, String), String> {
    reject_symlink_path(archive_path).map_err(|e| format!("Refusing unsafe archive path: {e}"))?;
    reject_windows_reparse_points(archive_path, "Choose a regular archive file.")?;
    let bytes =
        read_bounded_regular_file_if_present(archive_path, MAX_ARCHIVE_BYTES, "Library archive")
            .map_err(|e| format!("Could not read archive: {e}"))?
            .ok_or("The selected archive file could not be found.")?;
    let sha = sha256_hex(&bytes);
    Ok((bytes, sha))
}
