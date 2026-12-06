//! Reads files attached to a Local AI Chat message (`CloakChat/LocalContext.swift`):
//! plain text & code, PDFs, rich documents (RTF, DOCX, ODT), and local vision images
//! (PNG, JPEG, WebP, GIF, BMP). Audio, video, and legacy binary office formats remain
//! honestly refused until a Windows reader ships.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use cloak_core::{
    extract_docx_text, extract_odt_text, extract_pdf_text, extract_rtf_text,
    inspect_image_attachment,
};

use crate::AppError;
use crate::contract::{ChatAttachment, ChatAttachmentKind};

/// The Mac's cap on what one attachment keeps (`LocalContext.maxCharacters`).
const MAX_CHARACTERS: usize = 12_000;
/// The Mac's cap on an attached file's size (`LocalContext.maxFileBytes`).
const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
/// Image formats supported natively for Local AI vision models.
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp"];
/// Formats Windows cannot read yet (`LocalContext.fromAsync`, rows 110 partial & 111).
const NOT_YET_READ: &[&str] = &[
    "heic", "heif", "tiff", "tif", "rtfd", "doc", "m4a", "mp3", "wav", "aiff", "aif", "caf",
    "flac", "aac", "ogg", "opus", "mp4", "mov", "m4v",
];

/// The text or image payload of the file at `path`, read strictly on this PC.
#[tauri::command]
pub async fn read_chat_attachment(path: String) -> Result<ChatAttachment, AppError> {
    tauri::async_runtime::spawn_blocking(move || read(Path::new(&path)))
        .await
        .map_err(|e| AppError::Runtime(e.to_string()))?
}

fn clamp_text(raw: &str) -> (String, bool) {
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw).trim();
    let truncated = trimmed.chars().count() > MAX_CHARACTERS;
    let kept: String = trimmed.chars().take(MAX_CHARACTERS).collect();
    (kept, truncated)
}

fn read(path: &Path) -> Result<ChatAttachment, AppError> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let unreadable = || AppError::InvalidInput(format!("Couldn't read \"{name}\"."));
    let not_text = || AppError::InvalidInput(format!("\"{name}\" isn't a text file."));
    let empty_err = || AppError::InvalidInput(format!("\"{name}\" has no text."));

    // Follow links first, so a small link cannot carry a large file or a folder past the checks.
    let resolved = path.canonicalize().map_err(|_| unreadable())?;
    let extension = resolved
        .extension()
        .or_else(|| path.extension())
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if NOT_YET_READ.contains(&extension.as_str()) {
        return Err(AppError::InvalidInput(format!(
            "Cloak can't read \"{name}\" on this PC yet. Attach a text, PDF, DOCX, ODT, RTF, or PNG/JPEG/WebP image."
        )));
    }
    if resolved.is_dir() {
        return Err(not_text());
    }
    let mut bytes = Vec::new();
    File::open(&resolved)
        .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|_| unreadable())?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(AppError::InvalidInput(format!(
            "Couldn't read \"{name}\" (over 25 MB)."
        )));
    }

    if IMAGE_EXTENSIONS.contains(&extension.as_str()) {
        let (mime, dims, b64) = inspect_image_attachment(&extension, &bytes)
            .map_err(|reason| AppError::InvalidInput(format!("Couldn't read \"{name}\" ({reason}).")))?;
        let detail = dims
            .map(|(w, h)| format!("{w}×{h}"))
            .or_else(|| Some("Photo".to_string()));
        return Ok(ChatAttachment {
            name,
            text: String::new(),
            truncated: false,
            kind: ChatAttachmentKind::Image,
            detail,
            image_data_base64: Some(b64),
            image_mime_type: Some(mime),
        });
    }

    if extension == "pdf" {
        let (extracted, page_count) = extract_pdf_text(&bytes, MAX_CHARACTERS).map_err(|reason| {
            if reason == "no text" {
                empty_err()
            } else {
                AppError::InvalidInput(format!("Couldn't read \"{name}\" ({reason})."))
            }
        })?;
        let (text, truncated) = clamp_text(&extracted);
        if text.is_empty() {
            return Err(empty_err());
        }
        let detail = Some(format!(
            "{page_count} {}",
            if page_count == 1 { "page" } else { "pages" }
        ));
        return Ok(ChatAttachment {
            name,
            text,
            truncated,
            kind: ChatAttachmentKind::Pdf,
            detail,
            image_data_base64: None,
            image_mime_type: None,
        });
    }

    if matches!(extension.as_str(), "rtf" | "docx" | "odt") {
        let extracted = match extension.as_str() {
            "rtf" => extract_rtf_text(&bytes),
            "docx" => extract_docx_text(&bytes),
            "odt" => extract_odt_text(&bytes),
            _ => unreachable!(),
        }
        .map_err(|reason| {
            if reason == "no text" {
                empty_err()
            } else {
                unreadable()
            }
        })?;
        let (text, truncated) = clamp_text(&extracted);
        if text.is_empty() {
            return Err(empty_err());
        }
        return Ok(ChatAttachment {
            name,
            text,
            truncated,
            kind: ChatAttachmentKind::Document,
            detail: Some(extension.to_uppercase()),
            image_data_base64: None,
            image_mime_type: None,
        });
    }

    let decoded = decode(&bytes).ok_or_else(not_text)?;
    let (text, truncated) = clamp_text(&decoded);
    if text.is_empty() {
        return Err(empty_err());
    }
    Ok(ChatAttachment {
        name,
        text,
        truncated,
        kind: ChatAttachmentKind::Text,
        detail: None,
        image_data_base64: None,
        image_mime_type: None,
    })
}

/// UTF-16 when the file starts with its byte-order mark; otherwise text with
/// no NUL in its first 4 KB, as UTF-8 or else Latin-1.
fn decode(bytes: &[u8]) -> Option<String> {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ if bytes[..bytes.len().min(4096)].contains(&0) => None,
        _ => Some(match std::str::from_utf8(bytes) {
            Ok(text) => text.to_string(),
            Err(_) => bytes.iter().map(|&byte| char::from(byte)).collect(),
        }),
    }
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Option<String> {
    if bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| unit([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).ok()
}
