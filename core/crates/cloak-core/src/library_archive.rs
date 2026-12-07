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

/// Seconds between Unix epoch (`1970-01-01T00:00:00Z`) and Apple/CoreFoundation reference date
/// (`2001-01-01T00:00:00Z`), matching Swift `JSONEncoder`'s default `Date` encoding.
const APPLE_REFERENCE_DATE_OFFSET_SECS: f64 = 978_307_200.0;

fn datetime_to_apple_ref_secs(dt: DateTime<Utc>) -> f64 {
    let secs = dt.timestamp() as f64 + (dt.timestamp_subsec_nanos() as f64 / 1_000_000_000.0);
    secs - APPLE_REFERENCE_DATE_OFFSET_SECS
}

fn parse_flexible_datetime(val: Option<&serde_json::Value>) -> DateTime<Utc> {
    let Some(v) = val else {
        return Utc::now();
    };
    if let Some(s) = v.as_str()
        && let Ok(dt) = DateTime::parse_from_rfc3339(s)
    {
        return dt.with_timezone(&Utc);
    }
    if let Some(apple_secs) = v.as_f64()
        && apple_secs.is_finite()
    {
        let unix = apple_secs + APPLE_REFERENCE_DATE_OFFSET_SECS;
        let whole = unix.floor() as i64;
        let nanos = ((unix - unix.floor()) * 1_000_000_000.0).clamp(0.0, 999_999_999.0) as u32;
        if let Some(dt) = Utc.timestamp_opt(whole, nanos).single() {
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
        ProjectRoutePreference::KeepCurrent => "keepCurrent",
        ProjectRoutePreference::Local => "local",
        ProjectRoutePreference::Near => "near",
        ProjectRoutePreference::Venice => "venice",
        ProjectRoutePreference::Tempo => "boundless",
        ProjectRoutePreference::Surplus => "surplus",
        ProjectRoutePreference::Zkapi => "zkapi",
    }
}

fn parse_route_flexible(raw: Option<&str>) -> ProjectRoutePreference {
    match raw.unwrap_or("keepCurrent").trim() {
        "local" => ProjectRoutePreference::Local,
        "near" => ProjectRoutePreference::Near,
        "venice" => ProjectRoutePreference::Venice,
        "tempo" | "boundless" => ProjectRoutePreference::Tempo,
        "surplus" => ProjectRoutePreference::Surplus,
        "zkapi" => ProjectRoutePreference::Zkapi,
        _ => ProjectRoutePreference::KeepCurrent,
    }
}

/// Encodes `IntelligenceBundle` in canonical macOS `LibraryArchive.IntelligenceBundle` wire JSON
/// so macOS 0.7.0+, Windows, and Linux can all restore the exact same v2 `.cloaklibrary` file.
fn encode_portable_v2_payload(
    bundle: &IntelligenceBundle,
    stored_files: Vec<StoredFile>,
) -> serde_json::Value {
    let profile_items: Vec<serde_json::Value> = bundle
        .profile
        .entries
        .iter()
        .map(|entry| {
            let review_state = match entry.status {
                AiProfileEntryStatus::Approved => "approved",
                AiProfileEntryStatus::Pending => "pending",
            };
            serde_json::json!({
                "id": entry.id.to_string().to_uppercase(),
                "category": entry.category.as_str(),
                "text": entry.text,
                "isEnabled": bundle.profile.enabled_categories.contains(&entry.category),
                "reviewState": review_state,
                "provenance": {
                    "kind": map_source_to_mac_kind(&entry.source),
                    "sourceTitle": serde_json::Value::Null,
                    "sourceDate": serde_json::Value::Null,
                    "quote": serde_json::Value::Null,
                    "flags": []
                },
                "createdAt": datetime_to_apple_ref_secs(entry.created_at),
                "updatedAt": datetime_to_apple_ref_secs(entry.updated_at),
            })
        })
        .collect();

    let projects: Vec<serde_json::Value> = bundle
        .projects
        .iter()
        .map(|p| {
            serde_json::json!({
                "id": p.id.to_string().to_uppercase(),
                "name": p.name,
                "approvedFolders": p.approved_folders,
                "privateTerms": p.private_terms,
                "route": map_route_to_mac(p.route),
                "doorModelOverride": p.door_model_override,
                "localNotes": p.local_notes,
                "createdAt": datetime_to_apple_ref_secs(p.created_at),
                "updatedAt": datetime_to_apple_ref_secs(p.updated_at),
            })
        })
        .collect();

    let inbox_items: Option<Vec<serde_json::Value>> = bundle.inbox_items.as_ref().map(|items| {
        items
            .iter()
            .map(|item| {
                let source = serde_json::to_value(item.source)
                    .unwrap_or_else(|_| serde_json::json!("note"));
                let status = serde_json::to_value(item.status)
                    .unwrap_or_else(|_| serde_json::json!("inbox"));
                serde_json::json!({
                    "id": item.id.to_string().to_uppercase(),
                    "createdAt": datetime_to_apple_ref_secs(item.created_at),
                    "updatedAt": datetime_to_apple_ref_secs(item.updated_at),
                    "title": item.title,
                    "body": item.content,
                    "source": source,
                    "sourceName": item.source_label,
                    "detailBadge": serde_json::Value::Null,
                    "status": status,
                    "promotedTo": item.promoted_to,
                })
            })
            .collect()
    });

    let mut intel = serde_json::json!({
        "profile": {
            "version": 1,
            "updatedAt": datetime_to_apple_ref_secs(bundle.exported_at),
            "items": profile_items,
            "enabledCategories": bundle.profile.enabled_categories,
        },
        "userMemory": bundle.user_memory,
        "notesMemory": bundle.notes_memory,
        "projects": projects,
        "recipes": bundle.recipes,
        "exportedAt": datetime_to_apple_ref_secs(bundle.exported_at),
    });
    if let Some(inbox) = inbox_items
        && let Some(obj) = intel.as_object_mut()
    {
        obj.insert("inboxItems".to_string(), serde_json::Value::Array(inbox));
    }

    serde_json::json!({
        "files": stored_files,
        "intelligence": intel,
    })
}

/// Decodes either macOS-native v2 (`items`, `body`, `sourceName`, Apple ref-date `f64`, `"boundless"`)
/// or Rust-native v2 (`entries`, `content`, `sourceLabel`, RFC3339 strings, `"tempo"`).
fn decode_flexible_v2_payload(plaintext: &[u8]) -> Result<(Vec<StoredFile>, IntelligenceBundle), String> {
    if let Ok(native) = serde_json::from_slice::<IntelligencePayload>(plaintext) {
        return Ok((native.files, native.intelligence));
    }

    let root: serde_json::Value = serde_json::from_slice(plaintext)
        .map_err(|_| "Unsupported or damaged Library archive.".to_string())?;
    let files: Vec<StoredFile> = root
        .get("files")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let intel = root
        .get("intelligence")
        .ok_or_else(|| "Unsupported or damaged Library archive.".to_string())?;

    // Profile: supports both macOS `profile.items` and Rust `profile.entries`.
    let mut profile = AiProfileData::default();
    if let Some(prof_obj) = intel.get("profile") {
        if let Some(cats_val) = prof_obj.get("enabledCategories")
            && let Ok(cats) = serde_json::from_value(cats_val.clone())
        {
            profile.enabled_categories = cats;
        }
        if let Some(entries_arr) = prof_obj.get("entries").and_then(|v| v.as_array()) {
            for e in entries_arr {
                if let Ok(parsed) = serde_json::from_value::<AiProfileEntry>(e.clone()) {
                    profile.entries.push(parsed);
                }
            }
        } else if let Some(items_arr) = prof_obj.get("items").and_then(|v| v.as_array()) {
            for item in items_arr {
                let review_state = item
                    .get("reviewState")
                    .and_then(|v| v.as_str())
                    .unwrap_or("approved");
                if review_state == "dismissed" {
                    continue;
                }
                let Some(cat_str) = item.get("category").and_then(|v| v.as_str()) else {
                    continue;
                };
                let Ok(category) =
                    serde_json::from_value::<AiProfileCategory>(serde_json::json!(cat_str))
                else {
                    continue;
                };
                let text = item
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if text.is_empty() {
                    continue;
                }
                let id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .unwrap_or_else(Uuid::new_v4);
                let status = if review_state == "pending" {
                    AiProfileEntryStatus::Pending
                } else {
                    AiProfileEntryStatus::Approved
                };
                let source = item
                    .get("provenance")
                    .and_then(|p| p.get("kind"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("manual")
                    .to_string();
                profile.entries.push(AiProfileEntry {
                    id,
                    category,
                    text,
                    status,
                    source,
                    created_at: parse_flexible_datetime(item.get("createdAt")),
                    updated_at: parse_flexible_datetime(item.get("updatedAt")),
                });
            }
        }
    }

    let user_memory = intel
        .get("userMemory")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let notes_memory = intel
        .get("notesMemory")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let mut projects = Vec::new();
    if let Some(arr) = intel.get("projects").and_then(|v| v.as_array()) {
        for p in arr {
            let name = p
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if name.is_empty() {
                continue;
            }
            let id = p
                .get("id")
                .and_then(|v| v.as_str())
                .and_then(|s| Uuid::parse_str(s).ok())
                .unwrap_or_else(Uuid::new_v4);
            let approved_folders = p
                .get("approvedFolders")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            projects.push(ProjectProfile {
                id,
                name,
                approved_folders,
                private_terms: p
                    .get("privateTerms")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                route: parse_route_flexible(p.get("route").and_then(|v| v.as_str())),
                door_model_override: p
                    .get("doorModelOverride")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                local_notes: p
                    .get("localNotes")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                created_at: parse_flexible_datetime(p.get("createdAt")),
                updated_at: parse_flexible_datetime(p.get("updatedAt")),
            });
        }
    }

    let recipes = intel
        .get("recipes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let inbox_items = intel.get("inboxItems").and_then(|v| v.as_array()).map(|arr| {
        arr.iter()
            .filter_map(|item| {
                let title = item
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Untitled note")
                    .to_string();
                let content = item
                    .get("content")
                    .or_else(|| item.get("body"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if content.trim().is_empty() {
                    return None;
                }
                let id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .unwrap_or_else(Uuid::new_v4);
                let source = item
                    .get("source")
                    .and_then(|v| serde_json::from_value::<PrivateInboxSource>(v.clone()).ok())
                    .unwrap_or(PrivateInboxSource::Note);
                let status = item
                    .get("status")
                    .and_then(|v| serde_json::from_value::<PrivateInboxStatus>(v.clone()).ok())
                    .unwrap_or(PrivateInboxStatus::Inbox);
                let source_label = item
                    .get("sourceLabel")
                    .or_else(|| item.get("sourceName"))
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);
                let promoted_to = item
                    .get("promotedTo")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(ToString::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                Some(PrivateInboxItem {
                    id,
                    title,
                    content,
                    source,
                    source_label,
                    status,
                    promoted_to,
                    created_at: parse_flexible_datetime(item.get("createdAt")),
                    updated_at: parse_flexible_datetime(item.get("updatedAt")),
                })
            })
            .collect()
    });

    let exported_at = parse_flexible_datetime(intel.get("exportedAt"));
    Ok((
        files,
        IntelligenceBundle {
            profile,
            user_memory,
            notes_memory,
            projects,
            recipes,
            inbox_items,
            exported_at,
        },
    ))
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

fn acceptable_name(path: &str) -> bool {
    is_allowed_rag_file(Path::new(path))
        && !path.to_ascii_lowercase().ends_with(".ps1")
        && path.split('/').all(|name| {
            let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
            let reserved = matches!(
                stem.as_str(),
                "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
            ) || ["COM", "LPT"].iter().any(|p| {
                stem.strip_prefix(p)
                    .is_some_and(|n| n.len() == 1 && matches!(n.as_bytes()[0], b'1'..=b'9'))
            });
            !name.is_empty()
                && !name.starts_with('.')
                && !name.ends_with(['.', ' '])
                && !reserved
                && !name.chars().any(|c| {
                    c.is_control()
                        || matches!(
                            c,
                            '\\' | ':'
                                | '*'
                                | '?'
                                | '"'
                                | '<'
                                | '>'
                                | '|'
                                | '\u{2028}'
                                | '\u{2029}'
                        )
                })
        })
}

impl Collection {
    fn validated(files: Vec<(String, Vec<u8>)>) -> Result<Self, String> {
        if !(1..=4000).contains(&files.len()) {
            return Err("Select a collection with 1 to 4,000 indexed source files.".into());
        }
        let mut seen = HashSet::new();
        let mut directories = HashSet::new();
        let mut total = 0;
        for (path, data) in &files {
            if !acceptable_name(path) {
                return Err(
                    "This source name or type cannot be restored safely on both platforms.".into(),
                );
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
        let mut files = Vec::new();
        let mut total = 0;
        for doc in index
            .library_documents(folder_id)
            .map_err(|e| e.to_string())?
        {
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
        if password.graphemes(true).count() < 12 {
            return Err("Use a passphrase of at least 12 characters.".into());
        }
        let rng = SystemRandom::new();
        let mut salt = [0u8; 16];
        let mut nonce = [0u8; 12];
        rng.fill(&mut salt)
            .and_then(|_| rng.fill(&mut nonce))
            .map_err(|_| "Secure randomness unavailable.")?;
        let payload = Payload {
            files: self
                .files
                .into_iter()
                .map(|(path, data)| StoredFile {
                    path,
                    data: STANDARD.encode(data),
                })
                .collect(),
        };
        let mut ciphertext = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
        cipher(password, &salt)?
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(AAD),
                &mut ciphertext,
            )
            .map_err(|_| "Could not encrypt collection.")?;
        serde_json::to_vec(&Envelope {
            format: FORMAT.into(),
            version: 1,
            salt: STANDARD.encode(salt),
            nonce: STANDARD.encode(nonce),
            ciphertext: STANDARD.encode(ciphertext),
        })
        .map_err(|e| e.to_string())
    }

    pub fn open(path: &Path, password: &str) -> Result<Self, String> {
        let error = "Unsupported or damaged Library archive.";
        let file = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        file.take(ARCHIVE_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > ARCHIVE_LIMIT {
            return Err(error.into());
        }
        let env: Envelope = serde_json::from_slice(&bytes).map_err(|_| error)?;
        if env.format != FORMAT || env.version != 1 {
            return Err(error.into());
        }
        let salt: [u8; 16] = STANDARD
            .decode(env.salt)
            .map_err(|_| error)?
            .try_into()
            .map_err(|_| error)?;
        let nonce: [u8; 12] = STANDARD
            .decode(env.nonce)
            .map_err(|_| error)?
            .try_into()
            .map_err(|_| error)?;
        let mut data = STANDARD.decode(env.ciphertext).map_err(|_| error)?;
        let plaintext = cipher(password, &salt)?
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(AAD),
                &mut data,
            )
            .map_err(|_| "The passphrase is incorrect or the archive was changed.")?;
        let payload: Payload = serde_json::from_slice(plaintext).map_err(|_| error)?;
        let mut files = Vec::new();
        for file in payload.files {
            files.push((file.path, STANDARD.decode(file.data).map_err(|_| error)?));
        }
        Self::validated(files)
    }

    pub fn restore(self, parent: &Path) -> Result<PathBuf, String> {
        let stage = tempfile::Builder::new()
            .prefix(".cloak-restore-")
            .tempdir_in(parent)
            .map_err(|e| e.to_string())?;
        for (path, bytes) in self.files {
            let destination = stage.path().join(path);
            fs::create_dir_all(destination.parent().unwrap()).map_err(|e| e.to_string())?;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(destination)
                .and_then(|mut f| f.write_all(&bytes))
                .map_err(|e| e.to_string())?;
        }
        let result = parent.join(format!(
            "Cloak Library {}",
            &Uuid::new_v4().simple().to_string()[..8]
        ));
        if result.try_exists().map_err(|e| e.to_string())? {
            return Err("The restore destination already exists. Try again.".into());
        }
        fs::rename(stage.path(), &result).map_err(|e| e.to_string())?;
        Ok(result)
    }
}

fn cipher(password: &str, salt: &[u8]) -> Result<aead::LessSafeKey, String> {
    let mut key = Zeroizing::new([0u8; 32]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600_000).unwrap(),
        salt,
        password.as_bytes(),
        &mut *key,
    );
    Ok(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, &*key)
            .map_err(|_| "Could not create archive key.")?,
    ))
}

pub fn save_archive(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut staging =
        tempfile::NamedTempFile::new_in(path.parent().ok_or("Choose a destination file.")?)
            .map_err(|e| e.to_string())?;
    staging
        .write_all(bytes)
        .and_then(|_| staging.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    staging
        .persist_noclobber(path)
        .map_err(|e| format!("Choose a new filename for the archive. {e}"))?;
    Ok(())
}

/// Seals a password-encrypted v2 `.cloaklibrary` archive (`sh.regents.cloak.library/2` AAD)
/// containing Portable AI Profile, Local Memory, Projects, Recipes, optional Private Inbox
/// captures, and optional collection files.
pub fn seal_intelligence_archive(
    bundle: &IntelligenceBundle,
    collection: Option<Collection>,
    password: &str,
) -> Result<Vec<u8>, String> {
    if password.graphemes(true).count() < 12 {
        return Err("Use a passphrase of at least 12 characters.".into());
    }
    let rng = SystemRandom::new();
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 12];
    rng.fill(&mut salt)
        .and_then(|_| rng.fill(&mut nonce))
        .map_err(|_| "Secure randomness unavailable.")?;
    let stored_files: Vec<StoredFile> = collection
        .map(|c| {
            c.files
                .into_iter()
                .map(|(path, data)| StoredFile {
                    path,
                    data: STANDARD.encode(data),
                })
                .collect()
        })
        .unwrap_or_default();
    let payload = encode_portable_v2_payload(bundle, stored_files);
    let mut ciphertext = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    cipher(password, &salt)?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(AAD_V2),
            &mut ciphertext,
        )
        .map_err(|_| "Could not encrypt archive.")?;
    serde_json::to_vec(&Envelope {
        format: FORMAT.into(),
        version: 2,
        salt: STANDARD.encode(salt),
        nonce: STANDARD.encode(nonce),
        ciphertext: STANDARD.encode(ciphertext),
    })
    .map_err(|e| e.to_string())
}

/// Opens either a v1 (collection files) or v2 (collection + intelligence) `.cloaklibrary` archive
/// from raw bytes with version-bound AAD authentication.
pub fn open_archive_bytes(bytes: &[u8], password: &str) -> Result<OpenedArchive, String> {
    let error = "Unsupported or damaged Library archive.";
    if bytes.len() > ARCHIVE_LIMIT {
        return Err(error.into());
    }
    let env: Envelope = serde_json::from_slice(bytes).map_err(|_| error)?;
    if env.format != FORMAT || (env.version != 1 && env.version != 2) {
        return Err(error.into());
    }
    let salt: [u8; 16] = STANDARD
        .decode(env.salt)
        .map_err(|_| error)?
        .try_into()
        .map_err(|_| error)?;
    let nonce: [u8; 12] = STANDARD
        .decode(env.nonce)
        .map_err(|_| error)?
        .try_into()
        .map_err(|_| error)?;
    let mut data = STANDARD.decode(env.ciphertext).map_err(|_| error)?;
    let aad = if env.version == 2 { AAD_V2 } else { AAD };
    let plaintext = cipher(password, &salt)?
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(aad),
            &mut data,
        )
        .map_err(|_| "The passphrase is incorrect or the archive was changed.")?;

    if env.version == 1 {
        let payload: Payload = serde_json::from_slice(plaintext).map_err(|_| error)?;
        let mut files = Vec::new();
        for file in payload.files {
            files.push((file.path, STANDARD.decode(file.data).map_err(|_| error)?));
        }
        return Ok(OpenedArchive {
            version: 1,
            collection: Some(Collection::validated(files)?),
            intelligence: None,
        });
    }

    let (stored_files, intelligence) = decode_flexible_v2_payload(plaintext)?;
    let collection = if stored_files.is_empty() {
        None
    } else {
        let mut files = Vec::new();
        for file in stored_files {
            files.push((file.path, STANDARD.decode(file.data).map_err(|_| error)?));
        }
        Some(Collection::validated(files)?)
    };
    Ok(OpenedArchive {
        version: 2,
        collection,
        intelligence: Some(intelligence),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_profile::{AiProfileCategory, AiProfileEntry, AiProfileEntryStatus};
    use crate::private_inbox::{PrivateInboxSource, PrivateInboxStatus};

    #[test]
    fn v2_intelligence_archive_seals_opens_and_rejects_tampering() {
        let now = Utc::now();
        let mut profile = AiProfileData::default();
        profile.entries.push(AiProfileEntry {
            id: Uuid::new_v4(),
            category: AiProfileCategory::HowIWork,
            text: "Prefer strict clippy and concrete proofs.".into(),
            status: AiProfileEntryStatus::Approved,
            source: "manual".into(),
            created_at: now,
            updated_at: now,
        });
        let bundle = IntelligenceBundle {
            profile,
            user_memory: "Owner: Sean".into(),
            notes_memory: "- Verify v2 archives".into(),
            projects: Vec::new(),
            recipes: vec![serde_json::json!({ "title": "Renewals", "phrases": ["renew"] })],
            inbox_items: Some(vec![PrivateInboxItem {
                id: Uuid::new_v4(),
                title: "Checklist".into(),
                content: "Review Q4 lease.".into(),
                source: PrivateInboxSource::Note,
                source_label: None,
                status: PrivateInboxStatus::Inbox,
                promoted_to: Vec::new(),
                created_at: now,
                updated_at: now,
            }]),
            exported_at: now,
        };

        assert!(seal_intelligence_archive(&bundle, None, "short").is_err());
        let sealed =
            seal_intelligence_archive(&bundle, None, "correct-horse-battery-staple").unwrap();
        assert!(open_archive_bytes(&sealed, "wrong-passphrase-1234").is_err());

        let opened = open_archive_bytes(&sealed, "correct-horse-battery-staple").unwrap();
        assert_eq!(opened.version, 2);
        assert!(opened.collection.is_none());
        let restored = opened.intelligence.unwrap();
        assert_eq!(restored.profile.entries.len(), 1);
        assert_eq!(restored.user_memory, "Owner: Sean");
        assert_eq!(restored.inbox_items.unwrap().len(), 1);

        // Version downgrade / AAD mismatch fails closed.
        let mut env: serde_json::Value = serde_json::from_slice(&sealed).unwrap();
        env["version"] = serde_json::json!(1);
        let tampered = serde_json::to_vec(&env).unwrap();
        assert!(open_archive_bytes(&tampered, "correct-horse-battery-staple").is_err());
    }

    #[test]
    fn v2_archive_wire_format_interoperates_with_macos_swift_schema() {
        // Build an exact macOS Swift `LibraryArchive.sealIntelligence` plaintext payload
        // (Apple reference-date floats, `profile.items`, `inboxItems[].body/sourceName`,
        // `projects[].route == "boundless"`) and verify Rust opens it losslessly.
        let apple_ts = 786_700_800.0_f64; // ~2025-12-06T08:00:00Z
        let mac_plain = serde_json::json!({
            "files": [],
            "intelligence": {
                "profile": {
                    "version": 1,
                    "updatedAt": apple_ts,
                    "items": [
                        {
                            "id": "11111111-2222-4333-8444-555555555555",
                            "category": "how_i_work",
                            "text": "Prefer Swift 6 strict concurrency and Rust clippy.",
                            "isEnabled": true,
                            "reviewState": "approved",
                            "provenance": {
                                "kind": "claude",
                                "sourceTitle": "Mac Export",
                                "sourceDate": apple_ts,
                                "quote": "Prefer Swift 6 strict concurrency",
                                "flags": []
                            },
                            "createdAt": apple_ts,
                            "updatedAt": apple_ts
                        },
                        {
                            "id": "22222222-2222-4333-8444-555555555555",
                            "category": "about_me",
                            "text": "Dismissed candidate should not be imported.",
                            "isEnabled": true,
                            "reviewState": "dismissed",
                            "provenance": { "kind": "manual", "flags": [] },
                            "createdAt": apple_ts,
                            "updatedAt": apple_ts
                        }
                    ]
                },
                "userMemory": "Mac owner",
                "notesMemory": "- Synced from Mac",
                "projects": [
                    {
                        "id": "33333333-2222-4333-8444-555555555555",
                        "name": "Regents Mac",
                        "approvedFolders": ["/Users/sean/docs"],
                        "privateTerms": "Northstar",
                        "route": "boundless",
                        "doorModelOverride": "",
                        "localNotes": "Mac project notes.",
                        "createdAt": apple_ts,
                        "updatedAt": apple_ts
                    }
                ],
                "recipes": [{ "title": "Renewals", "phrases": ["renew"] }],
                "inboxItems": [
                    {
                        "id": "44444444-2222-4333-8444-555555555555",
                        "createdAt": apple_ts,
                        "updatedAt": apple_ts,
                        "title": "Mac note",
                        "body": "Captured on macOS Private Inbox.",
                        "source": "note",
                        "sourceName": "Quick Bar",
                        "detailBadge": null,
                        "status": "inbox",
                        "promotedTo": []
                    }
                ],
                "exportedAt": apple_ts
            }
        });

        let salt = [7u8; 16];
        let nonce = [9u8; 12];
        let mut ct = serde_json::to_vec(&mac_plain).unwrap();
        cipher("correct-horse-battery-staple", &salt)
            .unwrap()
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(AAD_V2),
                &mut ct,
            )
            .unwrap();
        let envelope = serde_json::to_vec(&Envelope {
            format: FORMAT.into(),
            version: 2,
            salt: STANDARD.encode(salt),
            nonce: STANDARD.encode(nonce),
            ciphertext: STANDARD.encode(ct),
        })
        .unwrap();

        let opened = open_archive_bytes(&envelope, "correct-horse-battery-staple").unwrap();
        assert_eq!(opened.version, 2);
        let intel = opened.intelligence.unwrap();
        assert_eq!(intel.profile.entries.len(), 1);
        assert_eq!(intel.profile.entries[0].category, AiProfileCategory::HowIWork);
        assert_eq!(intel.profile.entries[0].source, "claude");
        assert_eq!(intel.projects.len(), 1);
        assert_eq!(intel.projects[0].route, ProjectRoutePreference::Tempo);
        let inbox = intel.inbox_items.unwrap();
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].content, "Captured on macOS Private Inbox.");
        assert_eq!(inbox[0].source_label.as_deref(), Some("Quick Bar"));
    }
}
