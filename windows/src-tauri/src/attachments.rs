//! Reads files attached to a Local AI Chat message strictly on this PC:
//! plain text/code, PDFs (plus scanned-page OCR), RTF/DOCX/ODT, images (+ OCR),
//! and audio/video transcripts.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use cloak_core::{extract_docx_text, extract_odt_text, extract_rtf_text, inspect_image_attachment, read_pdf_pages};

use crate::AppError;
use crate::contract::{ChatAttachment, ChatAttachmentKind};
use crate::media_transcript;
use crate::picture_text::{self, Unread};

const MAX_CHARACTERS: usize = 12_000;
const MAX_TRANSCRIPT_CHARACTERS: usize = 48_000;
const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
const MAX_RECORDING_BYTES: u64 = 500 * 1024 * 1024;
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp"];
const AUDIO_EXTENSIONS: &[&str] = &["m4a", "mp3", "wav", "flac", "aac", "ogg", "opus"];
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "m4v"];
const NOT_YET_READ: &[&str] = &["heic", "heif", "tiff", "tif", "rtfd", "doc", "aiff", "aif", "caf"];

#[tauri::command]
pub async fn read_chat_attachment(path: String) -> Result<ChatAttachment, AppError> {
    let powershell = picture_text::powershell();
    tokio::task::spawn_blocking(move || read(Path::new(&path), powershell.as_deref())).await?
}

fn read_pictures(powershell: Option<&Path>, bytes: &[u8], pages: Option<&[usize]>) -> Result<Vec<String>, Unread> {
    tokio::runtime::Handle::current().block_on(picture_text::read(powershell, bytes, pages))
}
fn note_unread(unread: &Unread) {
    crate::session_log::note("attachments", format!("text in a picture went unread: {}", unread.words()));
}
fn clamp_text(raw: &str, most: usize) -> (String, bool) {
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw).trim();
    (trimmed.chars().take(most).collect(), trimmed.chars().count() > most)
}
fn length_words(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    let (h, m, s) = (total / 3600, total % 3600 / 60, total % 60);
    if h > 0 { format!("{h}h {m}m") } else if m > 0 { format!("{m}m {s}s") } else { format!("{s}s") }
}
fn timestamp(seconds: f64, with_hours: bool) -> String {
    let total = seconds.max(0.0).floor() as u64;
    let (h, m, s) = (total / 3600, total % 3600 / 60, total % 60);
    if with_hours || h > 0 { format!("{h:02}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

fn text_attachment(name: String, text: String, truncated: bool, kind: ChatAttachmentKind, detail: Option<String>) -> ChatAttachment {
    ChatAttachment { name, text, truncated, kind, detail, image_data_base64: None, image_mime_type: None }
}

fn read(path: &Path, powershell: Option<&Path>) -> Result<ChatAttachment, AppError> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
    let unreadable = || AppError::InvalidInput(format!("Couldn't read \"{name}\"."));
    let not_text = || AppError::InvalidInput(format!("\"{name}\" isn't a text file, PDF, document, photo or recording."));
    let empty_err = || AppError::InvalidInput(format!("\"{name}\" has no text."));

    let resolved = path.canonicalize().map_err(|_| unreadable())?;
    let ext = resolved.extension().or_else(|| path.extension()).map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if NOT_YET_READ.contains(&ext.as_str()) {
        return Err(AppError::InvalidInput(format!("Cloak can't read \"{name}\" on this PC yet. Attach a text file, PDF, document, photo or recording.")));
    }
    if resolved.is_dir() { return Err(not_text()); }

    let video = VIDEO_EXTENSIONS.contains(&ext.as_str());
    if video || AUDIO_EXTENSIONS.contains(&ext.as_str()) {
        if File::open(&resolved).and_then(|f| f.metadata()).map_err(|_| unreadable())?.len() > MAX_RECORDING_BYTES {
            return Err(AppError::InvalidInput(format!("Couldn't read \"{name}\" (over 500 MB).")));
        }
        let heard = tokio::runtime::Handle::current().block_on(media_transcript::read(powershell, path))
            .map_err(|why| AppError::InvalidInput(format!("Couldn't transcribe \"{name}\". {}", why.words())))?;
        if heard.phrases.is_empty() { return Err(AppError::InvalidInput(format!("Windows Speech found no words in \"{name}\"."))); }
        let with_hours = heard.seconds >= 3600.0;
        let lines: Vec<String> = heard.phrases.iter().map(|(at, w)| format!("[{}] {w}", timestamp(*at, with_hours))).collect();
        let length = length_words(heard.seconds);
        let (kind, heading, scope, badge) = if video {
            (ChatAttachmentKind::Video, "Video audio-track transcript", "audio track transcription only", "Audio track")
        } else { (ChatAttachmentKind::Audio, "Audio transcript", "transcription only", "Transcript") };
        let (text, truncated) = clamp_text(&format!(
            "{heading}: {name} ({length}, {}, Windows Speech, {scope}; no translation or speaker labels)\n\n{}", heard.locale, lines.join("\n")
        ), MAX_TRANSCRIPT_CHARACTERS);
        return Ok(text_attachment(name, text, truncated, kind, Some(format!("{length} · {badge}"))));
    }

    let mut bytes = Vec::new();
    File::open(&resolved).and_then(|f| f.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)).map_err(|_| unreadable())?;
    if bytes.len() as u64 > MAX_FILE_BYTES { return Err(AppError::InvalidInput(format!("Couldn't read \"{name}\" (over 25 MB)."))); }

    if IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        let (mime, (w, h), b64) = inspect_image_attachment(&ext, &bytes)
            .map_err(|r| AppError::InvalidInput(format!("Couldn't read \"{name}\" ({r}).")))?;
        let dims = format!("{w}×{h}");
        let seen = read_pictures(powershell, &bytes, None).inspect_err(note_unread).map(|t| t.concat()).unwrap_or_default();
        let (text, truncated) = if seen.is_empty() { (String::new(), false) }
            else { clamp_text(&format!("Image: {name} ({dims})\nExtracted content (on-device document OCR):\n{seen}"), MAX_CHARACTERS) };
        let badge = if text.is_empty() { "Photo" } else { "Text" };
        return Ok(ChatAttachment {
            name, text, truncated, kind: ChatAttachmentKind::Image,
            detail: Some(format!("{dims} · {badge}")), image_data_base64: Some(b64), image_mime_type: Some(mime),
        });
    }

    if ext == "pdf" {
        let pages = read_pdf_pages(&bytes, MAX_CHARACTERS).map_err(|r| AppError::InvalidInput(format!("Couldn't read \"{name}\" ({r}).")))?;
        let to_read = pages.to_read();
        let seen = if to_read.is_empty() { Ok(Vec::new()) } else {
            read_pictures(powershell, &bytes, Some(&to_read)).inspect_err(note_unread).map(|t| to_read.iter().copied().zip(t).collect())
        };
        let (text, truncated) = clamp_text(&pages.join(seen.as_deref().unwrap_or_default(), MAX_CHARACTERS), MAX_CHARACTERS);
        if text.is_empty() {
            return Err(match seen {
                Err(u) => AppError::InvalidInput(format!("Couldn't read the pages in \"{name}\". {}", u.words())),
                Ok(_) => empty_err(),
            });
        }
        let n = pages.total;
        return Ok(text_attachment(name, text, truncated, ChatAttachmentKind::Pdf, Some(format!("{n} {}", if n == 1 { "page" } else { "pages" }))));
    }

    if matches!(ext.as_str(), "rtf" | "docx" | "odt") {
        let extracted = match ext.as_str() {
            "rtf" => extract_rtf_text(&bytes), "docx" => extract_docx_text(&bytes), "odt" => extract_odt_text(&bytes), _ => unreachable!(),
        }.map_err(|r| if r == "no text" { empty_err() } else { unreadable() })?;
        let (text, truncated) = clamp_text(&extracted, MAX_CHARACTERS);
        if text.is_empty() { return Err(empty_err()); }
        return Ok(text_attachment(name, text, truncated, ChatAttachmentKind::Document, Some(ext.to_uppercase())));
    }

    let (text, truncated) = clamp_text(&decode(&bytes).ok_or_else(not_text)?, MAX_CHARACTERS);
    if text.is_empty() { return Err(empty_err()); }
    Ok(text_attachment(name, text, truncated, ChatAttachmentKind::Text, None))
}

fn decode(bytes: &[u8]) -> Option<String> {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ if bytes[..bytes.len().min(4096)].contains(&0) => None,
        _ => Some(std::str::from_utf8(bytes).map(str::to_string).unwrap_or_else(|_| bytes.iter().map(|&b| char::from(b)).collect())),
    }
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Option<String> {
    if bytes.len() % 2 != 0 { return None; }
    let units: Vec<u16> = bytes.chunks_exact(2).map(|p| unit([p[0], p[1]])).collect();
    String::from_utf16(&units).ok()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::TempDirGuard;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    const STUB: &str = "#!/bin/sh\ncd \"$(dirname \"$0\")\"\nprintf '%s\\0' \"$@\" > args\nprintf '%s' \"${CLOAK_PDF_PAGES-unset}\" > pages\nenv > environment\ncat > input\nprintf '[\"  Words on the page  \"]'\n";
    const RECORDING_STUB: &str = "#!/bin/sh\ncd \"$(dirname \"$0\")\"\nprintf '%s\\0' \"$@\" > args\nprintf '%s' \"$CLOAK_MEDIA_PATH\" > recording\nenv > environment\ncat > input\nprintf '30000000 en-US\\n12000000 Words in the recording\\n'\n";
    const HOSTILE: &str = "'; Remove-Item -Recurse $HOME; \"$(Get-Date)\" & calc #";
    const HOSTILE_FOLDER: &str = "$(touch pwned); `whoami`";

    fn stand_in(dir: &Path, program: &str) -> std::path::PathBuf {
        let stub = dir.join("powershell");
        std::fs::write(&stub, program).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        stub
    }
    fn command(script: &str) -> Vec<u8> {
        ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script].iter().flat_map(|a| a.bytes().chain([0])).collect()
    }
    fn scanned_pdf() -> Vec<u8> {
        let objs = ["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 >>", "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>"];
        let (mut pdf, mut offs) = (b"%PDF-1.4\n".to_vec(), Vec::new());
        for (i, o) in objs.iter().enumerate() { offs.push(pdf.len()); pdf.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes()); }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
        for off in offs { pdf.extend(format!("{off:010} 00000 n \n").bytes()); }
        pdf.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).bytes());
        pdf
    }
    fn photo() -> Vec<u8> { [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0].to_vec() }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_hostile_file_name_never_reaches_powershell() {
        let dir = TempDirGuard::new("picture-text");
        let (stub, folder, cmd) = (stand_in(dir.path(), STUB), dir.path().join(HOSTILE_FOLDER), command(include_str!("picture-text.ps1")));
        std::fs::create_dir(&folder).unwrap();
        for (ext, bytes, pages) in [("pdf", scanned_pdf(), "0"), ("png", photo(), "unset")] {
            let path = folder.join(format!("{HOSTILE}.{ext}"));
            std::fs::write(&path, &bytes).unwrap();
            let prog = stub.clone();
            let att = tokio::task::spawn_blocking(move || read(&path, Some(&prog))).await.unwrap().unwrap();
            assert!(att.text.ends_with("\nWords on the page"), "{}", att.text);
            assert_eq!((std::fs::read(dir.path().join("args")).unwrap(), std::fs::read_to_string(dir.path().join("pages")).unwrap(), std::fs::read(dir.path().join("input")).unwrap()), (cmd.clone(), pages.to_string(), bytes));
            let env = std::fs::read_to_string(dir.path().join("environment")).unwrap();
            assert!(!env.contains(HOSTILE) && !env.contains("whoami"));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_hostile_recording_name_never_reaches_a_command_line() {
        let dir = TempDirGuard::new("media-transcript");
        let (stub, folder) = (stand_in(dir.path(), RECORDING_STUB), dir.path().join(HOSTILE_FOLDER));
        std::fs::create_dir(&folder).unwrap();
        for ext in ["m4a", "mp4"] {
            let path = folder.join(format!("{HOSTILE}.{ext}"));
            std::fs::write(&path, b"a recording").unwrap();
            let (attached, prog) = (path.clone(), stub.clone());
            let att = tokio::task::spawn_blocking(move || read(&attached, Some(&prog))).await.unwrap().unwrap();
            assert!(att.text.ends_with(")\n\n[00:01] Words in the recording"), "{}", att.text);
            assert_eq!(std::fs::read(dir.path().join("args")).unwrap(), command(include_str!("media-transcript.ps1")));
            assert_eq!(std::fs::read(dir.path().join("recording")).unwrap(), path.as_os_str().as_bytes());
            assert!(std::fs::read(dir.path().join("input")).unwrap().is_empty());
            for line in std::fs::read_to_string(dir.path().join("environment")).unwrap().lines() {
                assert!(line.starts_with("CLOAK_MEDIA_PATH=") || !(line.contains(HOSTILE) || line.contains("whoami")), "{line}");
            }
        }
    }
}
