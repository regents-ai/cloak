//! Portable encrypted Library collections & v2 Intelligence Archives, shared with macOS.
use crate::ai_profile::{AiProfileCategory, AiProfileData, AiProfileEntry, AiProfileEntryStatus};
use crate::private_inbox::{PrivateInboxItem, PrivateInboxSource, PrivateInboxStatus};
use crate::projects::{ProjectProfile, ProjectRoutePreference};
use crate::rag::{LocalFolderRagIndex, is_allowed_rag_file, open_approved_folder, read_source};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, TimeZone, Utc};
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    io::{Read, Write},
    num::NonZeroU32,
    path::{Path, PathBuf},
};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;
use uuid::Uuid;
use zeroize::Zeroizing;

const FORMAT: &str = "sh.regents.cloak.library";
const AAD: &[u8] = b"sh.regents.cloak.library/1";
const AAD_V2: &[u8] = b"sh.regents.cloak.library/2";
const BYTE_LIMIT: usize = 64 * 1024 * 1024;
const ARCHIVE_LIMIT: usize = BYTE_LIMIT * 2;
const CONFLICT: &str = "The collection contains conflicting source paths.";
const DAMAGED_ERR: &str = "Unsupported or damaged Library archive.";
const APPLE_REFERENCE_DATE_OFFSET_SECS: f64 = 978_307_200.0;

#[derive(Serialize, Deserialize)]
struct Envelope {
    format: String,
    version: u8,
    salt: String,
    nonce: String,
    ciphertext: String,
}

#[derive(Serialize, Deserialize)]
struct Payload {
    files: Vec<StoredFile>,
}

/// Full portable personal intelligence payload sealed inside v2 `.cloaklibrary` archives
/// (`sh.regents.cloak.library/2` AAD, wire-compatible across macOS, Windows, and Linux).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntelligenceBundle {
    pub profile: AiProfileData,
    pub user_memory: String,
    pub notes_memory: String,
    #[serde(default)]
    pub projects: Vec<ProjectProfile>,
    #[serde(default)]
    pub recipes: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_items: Option<Vec<PrivateInboxItem>>,
    pub exported_at: DateTime<Utc>,
}

#[derive(Serialize, Deserialize)]
struct IntelligencePayload {
    files: Vec<StoredFile>,
    intelligence: IntelligenceBundle,
}

/// Decoded outcome from opening either a v1 (files only) or v2 (files + intelligence) archive.
pub struct OpenedArchive {
    pub version: u8,
    pub collection: Option<Collection>,
    pub intelligence: Option<IntelligenceBundle>,
}

#[derive(Serialize, Deserialize)]
struct StoredFile {
    path: String,
    data: String,
}

pub struct Collection {
    files: Vec<(String, Vec<u8>)>,
}

fn datetime_to_apple_ref_secs(dt: DateTime<Utc>) -> f64 {
    dt.timestamp() as f64 + (dt.timestamp_subsec_nanos() as f64 / 1_000_000_000.0) - APPLE_REFERENCE_DATE_OFFSET_SECS
}

fn parse_flexible_datetime(val: Option<&Value>) -> DateTime<Utc> {
    let Some(v) = val else { return Utc::now() };
    if let Some(dt) = v.as_str().and_then(|s| DateTime::parse_from_rfc3339(s).ok()) {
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

fn map_source_to_mac_kind(source: &str) -> &'static str {
    match source.trim().to_ascii_lowercase().as_str() {
        "chatgpt" | "chatgpt_export" => "chatGPT",
        "claude" | "claude_export" => "claude",
        "memory" => "memory",
        "voice" | "voice_note" | "voicenote" => "voiceNote",
        "private_inbox" | "privateinbox" | "inbox" => "privateInbox",
        _ => "manual",
    }
}

fn map_route_to_mac(route: ProjectRoutePreference) -> &'static str {
    match route {
        ProjectRoutePreference::KeepCurrent => "keepCurrent", ProjectRoutePreference::Local => "local",
        ProjectRoutePreference::Near => "near", ProjectRoutePreference::Venice => "venice",
        ProjectRoutePreference::Tempo => "boundless", ProjectRoutePreference::Surplus => "surplus",
        ProjectRoutePreference::BoundlessX402 => "boundlessX402",
        ProjectRoutePreference::BoundlessKey => "boundlessKey",
        ProjectRoutePreference::Zkapi => "zkapi", ProjectRoutePreference::PrimeInference => "primeInference",
        ProjectRoutePreference::OpenRouter => "openRouter", ProjectRoutePreference::Engy => "engy",
        ProjectRoutePreference::DeepInfra => "deepInfra", ProjectRoutePreference::AkashMl => "akashMl",
        ProjectRoutePreference::Malibu => "malibu",
        ProjectRoutePreference::Antseed => "antseed",
        ProjectRoutePreference::Chutes => "chutes",
        ProjectRoutePreference::OpenGradientPrivate => "openGradientPrivate",
        ProjectRoutePreference::OpenGradientVerified => "openGradientVerified", ProjectRoutePreference::Phala => "phala",
        ProjectRoutePreference::Pearl => "pearl",
        ProjectRoutePreference::Blackthorn => "blackthorn",
        ProjectRoutePreference::Gray => "gray",
        ProjectRoutePreference::Dolphin => "dolphin",
        ProjectRoutePreference::Fireworks => "fireworks",
        ProjectRoutePreference::Lutheos => "lutheos",
        ProjectRoutePreference::Morph => "morph",
        ProjectRoutePreference::Fluence => "fluence",
        ProjectRoutePreference::OffRouter => "offrouter",
    }
}

fn parse_route_flexible(raw: Option<&str>) -> ProjectRoutePreference {
    match raw.unwrap_or("keepCurrent").trim() {
        "local" => ProjectRoutePreference::Local, "near" => ProjectRoutePreference::Near,
        "venice" => ProjectRoutePreference::Venice, "tempo" | "boundless" => ProjectRoutePreference::Tempo,
        "surplus" => ProjectRoutePreference::Surplus,
        "boundlessX402" | "boundless_x402" | "boundless-x402" => ProjectRoutePreference::BoundlessX402,
        "boundlessKey" | "boundless_key" | "boundless-key" => ProjectRoutePreference::BoundlessKey,
        "zkapi" => ProjectRoutePreference::Zkapi,
        "primeInference" | "prime_inference" | "prime" => ProjectRoutePreference::PrimeInference,
        "openRouter" | "openrouter" => ProjectRoutePreference::OpenRouter,
        "engy" => ProjectRoutePreference::Engy, "deepInfra" | "deepinfra" => ProjectRoutePreference::DeepInfra,
        "akashMl" | "akashml" => ProjectRoutePreference::AkashMl,
        "malibu" => ProjectRoutePreference::Malibu,
        "antseed" => ProjectRoutePreference::Antseed,
        "chutes" => ProjectRoutePreference::Chutes,
        "openGradientPrivate" | "opengradient_private" | "opengradient" => ProjectRoutePreference::OpenGradientPrivate,
        "openGradientVerified" | "opengradient_verified" => ProjectRoutePreference::OpenGradientVerified,
        "phala" => ProjectRoutePreference::Phala,
        "pearl" => ProjectRoutePreference::Pearl,
        "blackthorn" | "arcium" => ProjectRoutePreference::Blackthorn,
        "gray" | "gray_ai" | "gray-ai" | "megaeth_gray" | "megaeth-gray" => {
            ProjectRoutePreference::Gray
        }
        "dolphin" | "dphn" | "dolphin_network" | "dolphin-network" => {
            ProjectRoutePreference::Dolphin
        }
        "fireworks" | "fireworks_ai" | "fireworks-ai" | "fireworksai" => {
            ProjectRoutePreference::Fireworks
        }
        "lutheos" | "lutheos_ai" | "lutheos-ai" | "lutheosai" => ProjectRoutePreference::Lutheos,
        "morph" | "morphllm" | "morph-llm" | "morph_llm" | "morph_ai" => {
            ProjectRoutePreference::Morph
        }
        "fluence" | "fluence_inference" | "fluence-inference" | "fluence_ai" | "fluenceai" => {
            ProjectRoutePreference::Fluence
        }
        "offrouter" | "offRouter" | "off_router" | "off-router" => {
            ProjectRoutePreference::OffRouter
        }
        _ => ProjectRoutePreference::KeepCurrent,
    }
}

pub fn parse_project_route_flexible(raw: Option<&str>) -> ProjectRoutePreference {
    parse_route_flexible(raw)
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

fn str_field<'a>(obj: &'a Value, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

fn uuid_field(obj: &Value) -> Uuid {
    str_field(obj, "id").and_then(|s| Uuid::parse_str(s).ok()).unwrap_or_else(Uuid::new_v4)
}

fn str_vec_field(obj: &Value, key: &str) -> Vec<String> {
    match obj.get(key) {
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

fn parse_inbox_source_flexible(val: Option<&Value>) -> PrivateInboxSource {
    if let Some(s) = val.and_then(|v| serde_json::from_value::<PrivateInboxSource>(v.clone()).ok()) {
        return s;
    }
    match val.and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "clipboard" => PrivateInboxSource::Clipboard,
        "file" | "document" => PrivateInboxSource::File,
        "pdf" => PrivateInboxSource::Pdf,
        "image_ocr" | "imageocr" | "ocr" => PrivateInboxSource::ImageOcr,
        "audio_transcript" | "audiotranscript" | "voice" => PrivateInboxSource::AudioTranscript,
        _ => PrivateInboxSource::Note,
    }
}

/// Encodes `IntelligenceBundle` in canonical macOS `LibraryArchive.IntelligenceBundle` wire JSON.
fn encode_portable_v2_payload(bundle: &IntelligenceBundle, stored_files: Vec<StoredFile>) -> Value {
    let profile_items: Vec<Value> = bundle.profile.entries.iter().map(|entry| {
        let is_disabled = bundle.profile.disabled_entry_ids.contains(&entry.id);
        let review_state = match entry.status {
            AiProfileEntryStatus::Approved => "approved",
            AiProfileEntryStatus::Pending if is_disabled => "approved",
            AiProfileEntryStatus::Pending => "pending",
        };
        let is_enabled = !is_disabled
            && entry.status == AiProfileEntryStatus::Approved
            && bundle.profile.enabled_categories.contains(&entry.category);
        json!({
            "id": entry.id.to_string().to_uppercase(),
            "category": entry.category.as_str(),
            "text": entry.text,
            "isEnabled": is_enabled,
            "reviewState": review_state,
            "provenance": {
                "kind": map_source_to_mac_kind(&entry.source),
                "sourceTitle": Value::Null,
                "sourceDate": Value::Null,
                "quote": Value::Null,
                "flags": []
            },
            "createdAt": datetime_to_apple_ref_secs(entry.created_at),
            "updatedAt": datetime_to_apple_ref_secs(entry.updated_at),
        })
    }).collect();

    let projects: Vec<Value> = bundle.projects.iter().map(|p| json!({
        "id": p.id.to_string().to_uppercase(),
        "name": p.name,
        "approvedFolders": p.approved_folders,
        "privateTerms": p.private_terms,
        "route": map_route_to_mac(p.route),
        "doorModelOverride": p.door_model_override,
        "localNotes": p.local_notes,
        "escalationPolicy": p.escalation_policy,
        "allowedProviders": p.allowed_providers,
        "allowedHosts": p.allowed_hosts,
        "retentionRequirement": p.retention_requirement,
        "maxTaskCostMicroUsd": p.max_task_cost_micro_usd,
        "pinnedModelIds": p.pinned_model_ids,
        "createdAt": datetime_to_apple_ref_secs(p.created_at),
        "updatedAt": datetime_to_apple_ref_secs(p.updated_at),
    })).collect();

    let mut intel = json!({
        "profile": {
            "version": 1,
            "updatedAt": datetime_to_apple_ref_secs(bundle.exported_at),
            "items": profile_items,
            "enabledCategories": bundle.profile.enabled_categories,
            "disabledEntryIds": bundle.profile.disabled_entry_ids,
        },
        "userMemory": bundle.user_memory,
        "notesMemory": bundle.notes_memory,
        "projects": projects,
        "recipes": bundle.recipes,
        "exportedAt": datetime_to_apple_ref_secs(bundle.exported_at),
    });

    if let Some(items) = &bundle.inbox_items
        && let Some(obj) = intel.as_object_mut()
    {
        let inbox: Vec<Value> = items.iter().map(|item| json!({
            "id": item.id.to_string().to_uppercase(),
            "createdAt": datetime_to_apple_ref_secs(item.created_at),
            "updatedAt": datetime_to_apple_ref_secs(item.updated_at),
            "title": item.title,
            "body": item.content,
            "source": serde_json::to_value(item.source).unwrap_or_else(|_| json!("note")),
            "sourceName": item.source_label,
            "detailBadge": Value::Null,
            "status": serde_json::to_value(item.status).unwrap_or_else(|_| json!("inbox")),
            "promotedTo": item.promoted_to,
        })).collect();
        obj.insert("inboxItems".into(), Value::Array(inbox));
    }

    json!({ "files": stored_files, "intelligence": intel })
}

/// Decodes either macOS-native v2 (`items`, `body`, `sourceName`, Apple ref-date `f64`, `"boundless"`)
/// or Rust-native v2 (`entries`, `content`, `sourceLabel`, RFC3339 strings, `"tempo"`).
fn decode_flexible_v2_payload(plaintext: &[u8]) -> Result<(Vec<StoredFile>, IntelligenceBundle), String> {
    let root: Value = serde_json::from_slice(plaintext).map_err(|_| DAMAGED_ERR.to_string())?;
    let is_strict_native = root
        .get("intelligence")
        .and_then(|i| i.get("profile"))
        .and_then(|p| p.get("entries"))
        .is_some();
    if is_strict_native
        && let Ok(native) = serde_json::from_value::<IntelligencePayload>(root.clone())
    {
        return Ok((native.files, native.intelligence));
    }

    let files: Vec<StoredFile> = match root.get("files") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => serde_json::from_value(v.clone()).map_err(|_| DAMAGED_ERR.to_string())?,
    };
    let intel = root.get("intelligence").ok_or_else(|| DAMAGED_ERR.to_string())?;

    let mut profile = AiProfileData::default();
    if let Some(prof) = intel.get("profile") {
        let has_explicit_cats = prof.get("enabledCategories").is_some();
        let has_explicit_dis = prof.get("disabledEntryIds").is_some();
        if let Some(cats_arr) = prof.get("enabledCategories").and_then(Value::as_array) {
            profile.enabled_categories = cats_arr
                .iter()
                .filter_map(|v| v.as_str().and_then(parse_category_flexible))
                .collect();
        }
        if let Some(dis) = prof.get("disabledEntryIds").and_then(|v| serde_json::from_value(v.clone()).ok()) {
            profile.disabled_entry_ids = dis;
        }
        if let Some(entries) = prof.get("entries").and_then(Value::as_array) {
            for e in entries {
                if let Ok(native) = serde_json::from_value::<AiProfileEntry>(e.clone()) {
                    profile.entries.push(native);
                    continue;
                }
                let text = str_field(e, "text").unwrap_or("").trim().to_string();
                let Some(cat) = str_field(e, "category").and_then(parse_category_flexible) else { continue };
                let review = str_field(e, "status").or_else(|| str_field(e, "reviewState")).unwrap_or("approved");
                if review.eq_ignore_ascii_case("dismissed") || text.is_empty() { continue; }
                let id = uuid_field(e);
                let is_enabled = e.get("enabled").or_else(|| e.get("isEnabled")).and_then(Value::as_bool).unwrap_or(true);
                let is_disabled = profile.disabled_entry_ids.contains(&id) || (!review.eq_ignore_ascii_case("pending") && !is_enabled);
                if is_disabled { profile.disabled_entry_ids.insert(id); }
                let status = if review.eq_ignore_ascii_case("pending") || is_disabled {
                    AiProfileEntryStatus::Pending
                } else {
                    AiProfileEntryStatus::Approved
                };
                profile.entries.push(AiProfileEntry {
                    id, category: cat, text, status,
                    source: str_field(e, "source").unwrap_or("manual").into(),
                    created_at: parse_flexible_datetime(e.get("createdAt")),
                    updated_at: parse_flexible_datetime(e.get("updatedAt")),
                });
            }
        } else if let Some(items) = prof.get("items").and_then(Value::as_array) {
            let (mut seen_cats, mut enabled_cats) = (HashSet::new(), HashSet::new());
            for item in items {
                let review = str_field(item, "reviewState").unwrap_or("approved");
                let text = str_field(item, "text").unwrap_or("").trim().to_string();
                let Some(cat) = str_field(item, "category").and_then(parse_category_flexible) else { continue };
                if review.eq_ignore_ascii_case("dismissed") || text.is_empty() { continue; }
                let is_enabled = item.get("isEnabled").and_then(Value::as_bool).unwrap_or(true);
                let id = uuid_field(item);
                seen_cats.insert(cat);
                if is_enabled { enabled_cats.insert(cat); }
                let is_item_disabled = if has_explicit_dis {
                    profile.disabled_entry_ids.contains(&id)
                } else {
                    !review.eq_ignore_ascii_case("pending") && !is_enabled
                };
                if !has_explicit_dis && is_item_disabled {
                    profile.disabled_entry_ids.insert(id);
                }
                // CR2-1: Never flip Mac-hidden (`isEnabled: false`) items back to shared (`Approved`).
                let status = if review.eq_ignore_ascii_case("pending")
                    || is_item_disabled
                    || (!has_explicit_dis && !is_enabled)
                {
                    AiProfileEntryStatus::Pending
                } else {
                    AiProfileEntryStatus::Approved
                };
                profile.entries.push(AiProfileEntry {
                    id, category: cat, text, status,
                    source: item.get("provenance").and_then(|p| str_field(p, "kind")).unwrap_or("manual").into(),
                    created_at: parse_flexible_datetime(item.get("createdAt")),
                    updated_at: parse_flexible_datetime(item.get("updatedAt")),
                });
            }
            if !has_explicit_cats {
                for cat in seen_cats { if !enabled_cats.contains(&cat) { profile.enabled_categories.remove(&cat); } }
            }
        }
    }

    let projects = intel
        .get("projects")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    if let Ok(native) = serde_json::from_value::<ProjectProfile>(p.clone()) {
                        let norm = native.normalized();
                        return (!norm.name.is_empty()).then_some(norm);
                    }
                    let name = str_field(p, "name").unwrap_or("").trim().to_string();
                    (!name.is_empty()).then(|| ProjectProfile {
                        id: uuid_field(p),
                        name,
                        approved_folders: str_vec_field(p, "approvedFolders"),
                        private_terms: str_field(p, "privateTerms").unwrap_or("").into(),
                        route: parse_route_flexible(str_field(p, "route")),
                        door_model_override: str_field(p, "doorModelOverride").unwrap_or("").into(),
                        local_notes: str_field(p, "localNotes").unwrap_or("").into(),
                        escalation_policy: p.get("escalationPolicy")
                            .and_then(|v| serde_json::from_value(v.clone()).ok())
                            .unwrap_or_default(),
                        allowed_providers: p.get("allowedProviders")
                            .and_then(|v| serde_json::from_value(v.clone()).ok())
                            .unwrap_or_default(),
                        allowed_hosts: str_vec_field(p, "allowedHosts"),
                        retention_requirement: p.get("retentionRequirement")
                            .and_then(|v| serde_json::from_value(v.clone()).ok())
                            .unwrap_or_default(),
                        max_task_cost_micro_usd: p.get("maxTaskCostMicroUsd").and_then(Value::as_u64),
                        pinned_model_ids: p.get("pinnedModelIds")
                            .and_then(|v| serde_json::from_value(v.clone()).ok())
                            .unwrap_or_default(),
                        created_at: parse_flexible_datetime(p.get("createdAt")),
                        updated_at: parse_flexible_datetime(p.get("updatedAt")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let inbox_items = intel.get("inboxItems").and_then(Value::as_array).map(|arr| {
        arr.iter()
            .filter_map(|item| {
                let content = str_field(item, "content").or_else(|| str_field(item, "body")).unwrap_or("").to_string();
                (!content.trim().is_empty()).then(|| PrivateInboxItem {
                    id: uuid_field(item),
                    title: str_field(item, "title").unwrap_or("Untitled note").into(),
                    content,
                    source: parse_inbox_source_flexible(item.get("source")),
                    source_label: str_field(item, "sourceLabel").or_else(|| str_field(item, "sourceName")).map(str::to_string),
                    status: item.get("status").and_then(|v| serde_json::from_value::<PrivateInboxStatus>(v.clone()).ok()).unwrap_or(PrivateInboxStatus::Inbox),
                    promoted_to: str_vec_field(item, "promotedTo"),
                    created_at: parse_flexible_datetime(item.get("createdAt")),
                    updated_at: parse_flexible_datetime(item.get("updatedAt")),
                })
            })
            .collect()
    });

    Ok((
        files,
        IntelligenceBundle {
            profile,
            user_memory: str_field(intel, "userMemory").unwrap_or("").into(),
            notes_memory: str_field(intel, "notesMemory").unwrap_or("").into(),
            projects,
            recipes: intel.get("recipes").and_then(Value::as_array).cloned().unwrap_or_default(),
            inbox_items,
            exported_at: parse_flexible_datetime(intel.get("exportedAt")),
        },
    ))
}

fn acceptable_name(path: &str) -> bool {
    is_allowed_rag_file(Path::new(path))
        && !path.to_ascii_lowercase().ends_with(".ps1")
        && path.split('/').all(|name| {
            let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
            let reserved = matches!(stem.as_str(), "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$")
                || ["COM", "LPT"].iter().any(|p| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && matches!(n.as_bytes()[0], b'1'..=b'9')));
            !name.is_empty()
                && !name.starts_with('.')
                && !name.ends_with(['.', ' '])
                && !reserved
                && !name.chars().any(|c| c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\u{2028}' | '\u{2029}'))
        })
}

fn encode_stored_files(files: Vec<(String, Vec<u8>)>) -> Vec<StoredFile> {
    files.into_iter().map(|(path, data)| StoredFile { path, data: STANDARD.encode(data) }).collect()
}

fn decode_stored_files(stored: Vec<StoredFile>) -> Result<Vec<(String, Vec<u8>)>, String> {
    stored
        .into_iter()
        .map(|f| Ok((f.path, STANDARD.decode(f.data).map_err(|_| DAMAGED_ERR)?)))
        .collect()
}

fn cipher(password: &str, salt: &[u8]) -> Result<aead::LessSafeKey, String> {
    let mut key = Zeroizing::new([0u8; 32]);
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(600_000).unwrap(), salt, password.as_bytes(), &mut *key);
    Ok(aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &*key).map_err(|_| "Could not create archive key.")?))
}

pub fn seal_raw_envelope(version: u8, password: &str, plaintext: &[u8]) -> Result<Vec<u8>, String> {
    if version != 1 && version != 2 {
        return Err(DAMAGED_ERR.into());
    }
    if password.graphemes(true).count() < 12 {
        return Err("Use a passphrase of at least 12 characters.".into());
    }
    let rng = SystemRandom::new();
    let (mut salt, mut nonce) = ([0u8; 16], [0u8; 12]);
    rng.fill(&mut salt).and_then(|_| rng.fill(&mut nonce)).map_err(|_| "Secure randomness unavailable.")?;
    let mut ciphertext = plaintext.to_vec();
    let aad = if version == 2 { AAD_V2 } else { AAD };
    cipher(password, &salt)?
        .seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(aad), &mut ciphertext)
        .map_err(|_| "Could not encrypt archive.")?;
    serde_json::to_vec(&Envelope {
        format: FORMAT.into(),
        version,
        salt: STANDARD.encode(salt),
        nonce: STANDARD.encode(nonce),
        ciphertext: STANDARD.encode(ciphertext),
    })
    .map_err(|e| e.to_string())
}

pub fn open_raw_envelope(bytes: &[u8], password: &str) -> Result<(u8, Vec<u8>), String> {
    open_envelope(bytes, password, &[1, 2])
}

fn seal_envelope(version: u8, _aad: &[u8], password: &str, payload: &impl Serialize, err_msg: &str) -> Result<Vec<u8>, String> {
    let plaintext = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    seal_raw_envelope(version, password, &plaintext).map_err(|e| if e == "Could not encrypt archive." { err_msg.into() } else { e })
}

fn open_envelope(bytes: &[u8], password: &str, allowed_versions: &[u8]) -> Result<(u8, Vec<u8>), String> {
    if bytes.len() > ARCHIVE_LIMIT {
        return Err(DAMAGED_ERR.into());
    }
    let env: Envelope = serde_json::from_slice(bytes).map_err(|_| DAMAGED_ERR)?;
    if env.format != FORMAT || !allowed_versions.contains(&env.version) {
        return Err(DAMAGED_ERR.into());
    }
    let salt: [u8; 16] = STANDARD.decode(env.salt).map_err(|_| DAMAGED_ERR)?.try_into().map_err(|_| DAMAGED_ERR)?;
    let nonce: [u8; 12] = STANDARD.decode(env.nonce).map_err(|_| DAMAGED_ERR)?.try_into().map_err(|_| DAMAGED_ERR)?;
    let mut data = STANDARD.decode(env.ciphertext).map_err(|_| DAMAGED_ERR)?;
    let aad = if env.version == 2 { AAD_V2 } else { AAD };
    let plain_len = cipher(password, &salt)?
        .open_in_place(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(aad), &mut data)
        .map_err(|_| "The passphrase is incorrect or the archive was changed.")?
        .len();
    data.truncate(plain_len);
    Ok((env.version, data))
}

impl Collection {
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn total_bytes(&self) -> usize {
        self.files.iter().map(|(_, b)| b.len()).sum()
    }

    fn validated(files: Vec<(String, Vec<u8>)>) -> Result<Self, String> {
        if !(1..=4000).contains(&files.len()) {
            return Err("Select a collection with 1 to 4,000 indexed source files.".into());
        }
        let (mut seen, mut directories, mut total) = (HashSet::new(), HashSet::new(), 0);
        for (path, data) in &files {
            if !acceptable_name(path) {
                return Err("This source name or type cannot be restored safely on both platforms.".into());
            }
            let key = path.nfc().collect::<String>().to_lowercase();
            if directories.contains(&key) || !seen.insert(key.clone()) {
                return Err(CONFLICT.into());
            }
            for (end, _) in key.match_indices('/') {
                if seen.contains(&key[..end]) {
                    return Err(CONFLICT.into());
                }
                directories.insert(key[..end].to_string());
            }
            if data.len() > BYTE_LIMIT - total {
                return Err("The collection exceeds 64 MiB.".into());
            }
            total += data.len();
        }
        Ok(Self { files })
    }

    pub fn from_folder(index: &mut LocalFolderRagIndex, folder_id: &str) -> Result<Self, String> {
        let folder = index.reindex_folder(folder_id).map_err(|e| e.to_string())?;
        let dir = open_approved_folder(Path::new(&folder.path)).map_err(|e| e.to_string())?;
        let (mut files, mut total) = (Vec::new(), 0);
        for doc in index.library_documents(folder_id).map_err(|e| e.to_string())? {
            let data = read_source(&dir, &doc.relative_path).map_err(|e| e.to_string())?;
            if data.len() > BYTE_LIMIT - total {
                return Err("The collection exceeds 64 MiB.".into());
            }
            total += data.len();
            files.push((doc.relative_path, data));
        }
        Self::validated(files)
    }

    pub fn seal(self, password: &str) -> Result<Vec<u8>, String> {
        let payload = Payload { files: encode_stored_files(self.files) };
        seal_envelope(1, AAD, password, &payload, "Could not encrypt collection.")
    }

    pub fn open(path: &Path, password: &str) -> Result<Self, String> {
        let mut bytes = Vec::new();
        fs::File::open(path)
            .map_err(|e| e.to_string())?
            .take(ARCHIVE_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        let (_, plaintext) = open_envelope(&bytes, password, &[1])?;
        let payload: Payload = serde_json::from_slice(&plaintext).map_err(|_| DAMAGED_ERR)?;
        Self::validated(decode_stored_files(payload.files)?)
    }

    pub fn restore(self, parent: &Path) -> Result<PathBuf, String> {
        let stage = tempfile::Builder::new().prefix(".cloak-restore-").tempdir_in(parent).map_err(|e| e.to_string())?;
        for (path, bytes) in self.files {
            let dst = stage.path().join(path);
            fs::create_dir_all(dst.parent().unwrap()).map_err(|e| e.to_string())?;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(dst)
                .and_then(|mut f| f.write_all(&bytes))
                .map_err(|e| e.to_string())?;
        }
        let result = parent.join(format!("Cloak Library {}", &Uuid::new_v4().simple().to_string()[..8]));
        if result.try_exists().map_err(|e| e.to_string())? {
            return Err("The restore destination already exists. Try again.".into());
        }
        fs::rename(stage.path(), &result).map_err(|e| e.to_string())?;
        Ok(result)
    }
}

pub fn save_archive(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut staging = tempfile::NamedTempFile::new_in(path.parent().ok_or("Choose a destination file.")?).map_err(|e| e.to_string())?;
    staging.write_all(bytes).and_then(|_| staging.as_file().sync_all()).map_err(|e| e.to_string())?;
    staging.persist_noclobber(path).map_err(|e| format!("Choose a new filename for the archive. {e}"))?;
    Ok(())
}

/// Builds canonical portable v2 JSON (`{ "files", "intelligence" }`) before sealing.
pub fn encode_intelligence_v2_json(
    bundle: &IntelligenceBundle,
    collection: Option<Collection>,
) -> Value {
    let stored = collection.map(|c| encode_stored_files(c.files)).unwrap_or_default();
    encode_portable_v2_payload(bundle, stored)
}

/// Decodes an already-decrypted v1 or v2 `.cloaklibrary` plaintext envelope.
pub fn decode_archive_plaintext(version: u8, plaintext: &[u8]) -> Result<OpenedArchive, String> {
    if version == 1 {
        let payload: Payload = serde_json::from_slice(plaintext).map_err(|_| DAMAGED_ERR)?;
        return Ok(OpenedArchive {
            version: 1,
            collection: Some(Collection::validated(decode_stored_files(payload.files)?)?),
            intelligence: None,
        });
    }
    if version != 2 {
        return Err(DAMAGED_ERR.into());
    }
    let (stored, intelligence) = decode_flexible_v2_payload(plaintext)?;
    let collection = (!stored.is_empty()).then(|| Collection::validated(decode_stored_files(stored)?)).transpose()?;
    Ok(OpenedArchive { version: 2, collection, intelligence: Some(intelligence) })
}

/// Seals a password-encrypted v2 `.cloaklibrary` archive (`sh.regents.cloak.library/2` AAD).
pub fn seal_intelligence_archive(
    bundle: &IntelligenceBundle,
    collection: Option<Collection>,
    password: &str,
) -> Result<Vec<u8>, String> {
    let payload = encode_intelligence_v2_json(bundle, collection);
    seal_envelope(2, AAD_V2, password, &payload, "Could not encrypt archive.")
}

/// Opens either a v1 (collection files) or v2 (collection + intelligence) `.cloaklibrary` archive
/// from raw bytes with version-bound AAD authentication.
pub fn open_archive_bytes(bytes: &[u8], password: &str) -> Result<OpenedArchive, String> {
    let (version, plaintext) = open_envelope(bytes, password, &[1, 2])?;
    decode_archive_plaintext(version, &plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v2_intelligence_archive_seals_opens_and_rejects_tampering() {
        let now = Utc::now();
        let mut profile = AiProfileData::default();
        profile.entries.push(AiProfileEntry {
            id: Uuid::new_v4(), category: AiProfileCategory::HowIWork,
            text: "Prefer strict clippy and concrete proofs.".into(), status: AiProfileEntryStatus::Approved,
            source: "manual".into(), created_at: now, updated_at: now,
        });
        let bundle = IntelligenceBundle {
            profile, user_memory: "Owner: Sean".into(), notes_memory: "- Verify v2 archives".into(),
            projects: Vec::new(), recipes: vec![json!({ "title": "Renewals", "phrases": ["renew"] })],
            inbox_items: Some(vec![PrivateInboxItem {
                id: Uuid::new_v4(), title: "Checklist".into(), content: "Review Q4 lease.".into(),
                source: PrivateInboxSource::Note, source_label: None, status: PrivateInboxStatus::Inbox,
                promoted_to: Vec::new(), created_at: now, updated_at: now,
            }]),
            exported_at: now,
        };

        assert!(seal_intelligence_archive(&bundle, None, "short").is_err());
        let sealed = seal_intelligence_archive(&bundle, None, "correct-horse-battery-staple").unwrap();
        assert!(open_archive_bytes(&sealed, "wrong-passphrase-1234").is_err());

        let opened = open_archive_bytes(&sealed, "correct-horse-battery-staple").unwrap();
        assert_eq!(opened.version, 2);
        assert!(opened.collection.is_none());
        let restored = opened.intelligence.unwrap();
        assert_eq!(restored.profile.entries.len(), 1);
        assert_eq!(restored.user_memory, "Owner: Sean");
        assert_eq!(restored.inbox_items.unwrap().len(), 1);

        let mut env: Value = serde_json::from_slice(&sealed).unwrap();
        env["version"] = json!(1);
        assert!(open_archive_bytes(&serde_json::to_vec(&env).unwrap(), "correct-horse-battery-staple").is_err());
    }

    #[test]
    fn v2_archive_wire_format_interoperates_with_macos_swift_schema() {
        let ts = 786_700_800.0_f64;
        let mac_plain = json!({
            "files": [],
            "intelligence": {
                "profile": {
                    "version": 1, "updatedAt": ts,
                    "items": [
                        {
                            "id": "11111111-2222-4333-8444-555555555555", "category": "how_i_work",
                            "text": "Prefer Swift 6 strict concurrency and Rust clippy.",
                            "isEnabled": true, "reviewState": "approved",
                            "provenance": { "kind": "claude", "sourceTitle": "Mac Export", "sourceDate": ts, "quote": "Prefer Swift 6 strict concurrency", "flags": [] },
                            "createdAt": ts, "updatedAt": ts
                        },
                        {
                            "id": "22222222-2222-4333-8444-555555555555", "category": "about_me",
                            "text": "Dismissed candidate should not be imported.",
                            "isEnabled": true, "reviewState": "dismissed",
                            "provenance": { "kind": "manual", "flags": [] },
                            "createdAt": ts, "updatedAt": ts
                        },
                        {
                            "id": "55555555-2222-4333-8444-555555555555", "category": "my_projects",
                            "text": "Hidden on Mac must stay unshared on Windows/Linux.",
                            "isEnabled": false, "reviewState": "approved",
                            "provenance": { "kind": "manual", "flags": [] },
                            "createdAt": ts, "updatedAt": ts
                        }
                    ]
                },
                "userMemory": "Mac owner", "notesMemory": "- Synced from Mac",
                "projects": [{
                    "id": "33333333-2222-4333-8444-555555555555", "name": "Regents Mac",
                    "approvedFolders": ["/Users/sean/docs"], "privateTerms": "Northstar",
                    "route": "boundless", "doorModelOverride": "", "localNotes": "Mac project notes.",
                    "createdAt": ts, "updatedAt": ts
                }],
                "recipes": [{ "title": "Renewals", "phrases": ["renew"] }],
                "inboxItems": [{
                    "id": "44444444-2222-4333-8444-555555555555", "createdAt": ts, "updatedAt": ts,
                    "title": "Mac note", "body": "Captured on macOS Private Inbox.",
                    "source": "note", "sourceName": "Quick Bar", "detailBadge": null, "status": "inbox", "promotedTo": []
                }],
                "exportedAt": ts
            }
        });

        let (salt, nonce) = ([7u8; 16], [9u8; 12]);
        let mut ct = serde_json::to_vec(&mac_plain).unwrap();
        cipher("correct-horse-battery-staple", &salt)
            .unwrap()
            .seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(AAD_V2), &mut ct)
            .unwrap();
        let envelope = serde_json::to_vec(&Envelope {
            format: FORMAT.into(), version: 2,
            salt: STANDARD.encode(salt), nonce: STANDARD.encode(nonce), ciphertext: STANDARD.encode(ct),
        }).unwrap();

        let opened = open_archive_bytes(&envelope, "correct-horse-battery-staple").unwrap();
        assert_eq!(opened.version, 2);
        let intel = opened.intelligence.unwrap();
        assert_eq!(intel.profile.entries.len(), 2);
        assert_eq!((intel.profile.entries[0].category, intel.profile.entries[0].status, intel.profile.entries[0].source.as_str()), (AiProfileCategory::HowIWork, AiProfileEntryStatus::Approved, "claude"));
        assert_eq!((intel.profile.entries[1].category, intel.profile.entries[1].status), (AiProfileCategory::MyProjects, AiProfileEntryStatus::Pending));
        assert!(!intel.profile.enabled_categories.contains(&AiProfileCategory::MyProjects));
        assert_eq!(intel.projects.len(), 1);
        assert_eq!(intel.projects[0].route, ProjectRoutePreference::Tempo);
        let inbox = intel.inbox_items.unwrap();
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].content, "Captured on macOS Private Inbox.");
        assert_eq!(inbox[0].source_label.as_deref(), Some("Quick Bar"));
    }
}
