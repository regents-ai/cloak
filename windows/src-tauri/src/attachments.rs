//! Reads a file attached to a Chat message, as the Mac's plain-text reader
//! does (`LocalContext.fromPlainText`): text and code only on Windows.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::AppError;
use crate::contract::ChatAttachment;

/// The Mac's cap on what one attachment keeps (`LocalContext.maxCharacters`).
const MAX_CHARACTERS: usize = 12_000;
/// The Mac's cap on an attached file's size (`LocalContext.maxFileBytes`).
const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
/// Files the Mac reads with a PDF, photo, document or speech reader that
/// Windows does not have yet (`LocalContext.fromAsync`).
const NOT_YET_READ: &[&str] = &[
    "pdf", "png", "jpg", "jpeg", "heic", "heif", "webp", "tiff", "tif", "bmp", "gif", "rtf",
    "rtfd", "docx", "doc", "odt", "m4a", "mp3", "wav", "aiff", "aif", "caf", "flac", "aac", "ogg",
    "opus", "mp4", "mov", "m4v",
];

/// The text of the file at `path`, read on this PC.
#[tauri::command]
pub async fn read_chat_attachment(path: String) -> Result<ChatAttachment, AppError> {
    tauri::async_runtime::spawn_blocking(move || read(Path::new(&path)))
        .await
        .map_err(|e| AppError::Runtime(e.to_string()))?
}

fn read(path: &Path) -> Result<ChatAttachment, AppError> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let unreadable = || AppError::InvalidInput(format!("Couldn't read \"{name}\"."));
    let not_text = || AppError::InvalidInput(format!("\"{name}\" isn't a text file."));

    // Follow links first, so a small link cannot carry a large file or a folder past the checks.
    let resolved = path.canonicalize().map_err(|_| unreadable())?;
    let extension = resolved
        .extension()
        .or_else(|| path.extension())
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if NOT_YET_READ.contains(&extension.as_str()) {
        return Err(AppError::InvalidInput(format!(
            "Cloak can't read \"{name}\" on this PC yet. Attach a text or code file."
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
        return Err(AppError::InvalidInput(format!("Couldn't read \"{name}\" (over 25 MB).")));
    }
    let decoded = decode(&bytes).ok_or_else(not_text)?;
    let text = decoded.strip_prefix('\u{feff}').unwrap_or(&decoded).trim();
    if text.is_empty() {
        return Err(AppError::InvalidInput(format!("\"{name}\" has no text.")));
    }
    let truncated = text.chars().count() > MAX_CHARACTERS;
    Ok(ChatAttachment {
        name,
        text: text.chars().take(MAX_CHARACTERS).collect(),
        truncated,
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
