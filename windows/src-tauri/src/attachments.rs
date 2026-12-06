//! Reads files attached to a Local AI Chat message (`CloakChat/LocalContext.swift`):
//! plain text & code, PDFs with the text in their scanned pages, rich documents (RTF, DOCX,
//! ODT), local vision images (PNG, JPEG, WebP, GIF, BMP) with the text in them, and the
//! transcript of an audio recording or a video's sound track. HEIC, TIFF, AIFF and CAF files
//! and legacy binary office formats remain honestly refused until a Windows reader ships.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use cloak_core::{
    extract_docx_text, extract_odt_text, extract_rtf_text, inspect_image_attachment, read_pdf_pages,
};

use crate::AppError;
use crate::contract::{ChatAttachment, ChatAttachmentKind};
use crate::media_transcript;
use crate::picture_text::{self, Unread};

/// The Mac's cap on what one attachment keeps (`LocalContext.maxCharacters`).
const MAX_CHARACTERS: usize = 12_000;
/// The Mac's cap on what a transcript keeps (`LocalContext.maxTranscriptCharacters`).
const MAX_TRANSCRIPT_CHARACTERS: usize = 48_000;
/// The Mac's cap on an attached file's size (`LocalContext.maxFileBytes`).
const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
/// The Mac's cap on a recording's size (`LocalContext.maxMediaFileBytes`).
const MAX_RECORDING_BYTES: u64 = 500 * 1024 * 1024;
/// Image formats supported natively for Local AI vision models.
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp"];
/// The Mac's recordings (`LocalContext.audioExtensions`) that Windows' media stack decodes;
/// Ogg and Opus only where Microsoft's Web Media Extensions are installed.
const AUDIO_EXTENSIONS: &[&str] = &["m4a", "mp3", "wav", "flac", "aac", "ogg", "opus"];
/// The Mac's videos (`LocalContext.videoExtensions`), whose sound track is transcribed.
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "m4v"];
/// Formats Windows cannot read yet (`LocalContext.fromAsync`, rows 110 partial & 111): Apple's
/// AIFF and CAF recordings have no reader in Windows' media stack.
const NOT_YET_READ: &[&str] = &["heic", "heif", "tiff", "tif", "rtfd", "doc", "aiff", "aif", "caf"];

/// The text or image payload of the file at `path`, read strictly on this PC.
#[tauri::command]
pub async fn read_chat_attachment(path: String) -> Result<ChatAttachment, AppError> {
    let powershell = picture_text::powershell();
    tokio::task::spawn_blocking(move || read(Path::new(&path), powershell.as_deref())).await?
}

/// The text in the pictures in `bytes` (`picture_text::read`), waited for on the blocking
/// thread the attachment is read on.
fn read_pictures(
    powershell: Option<&Path>,
    bytes: &[u8],
    pages: Option<&[usize]>,
) -> Result<Vec<String>, Unread> {
    tokio::runtime::Handle::current().block_on(picture_text::read(powershell, bytes, pages))
}

/// Keeps why the text in a picture went unread in this session's log, without the file's name.
fn note_unread(unread: &Unread) {
    crate::session_log::note(
        "attachments",
        format!("text in a picture went unread: {}", unread.words()),
    );
}

fn clamp_text(raw: &str, most: usize) -> (String, bool) {
    let trimmed = raw.strip_prefix('\u{feff}').unwrap_or(raw).trim();
    let truncated = trimmed.chars().count() > most;
    let kept: String = trimmed.chars().take(most).collect();
    (kept, truncated)
}

/// A recording's length as the Mac writes it (`LocalContext.formatDuration`): `1h 5m`,
/// `4m 12s` or `9s`.
fn length_words(seconds: f64) -> String {
    let total = seconds.max(0.0).round() as u64;
    let (hours, minutes, rest) = (total / 3600, total % 3600 / 60, total % 60);
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {rest}s")
    } else {
        format!("{rest}s")
    }
}

/// Where a phrase starts, as the Mac writes it (`LocalContext.formatTimestamp`): `04:12`, or
/// `01:04:12` when the recording is an hour or longer.
fn timestamp(seconds: f64, with_hours: bool) -> String {
    let total = seconds.max(0.0).floor() as u64;
    let (hours, minutes, rest) = (total / 3600, total % 3600 / 60, total % 60);
    if with_hours || hours > 0 {
        format!("{hours:02}:{minutes:02}:{rest:02}")
    } else {
        format!("{minutes:02}:{rest:02}")
    }
}

fn read(path: &Path, powershell: Option<&Path>) -> Result<ChatAttachment, AppError> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let unreadable = || AppError::InvalidInput(format!("Couldn't read \"{name}\"."));
    let not_text = || {
        AppError::InvalidInput(format!(
            "\"{name}\" isn't a text file, PDF, document, photo or recording."
        ))
    };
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
            "Cloak can't read \"{name}\" on this PC yet. Attach a text file, PDF, document, photo or recording."
        )));
    }
    if resolved.is_dir() {
        return Err(not_text());
    }

    let video = VIDEO_EXTENSIONS.contains(&extension.as_str());
    if video || AUDIO_EXTENSIONS.contains(&extension.as_str()) {
        let size = File::open(&resolved)
            .and_then(|file| file.metadata())
            .map_err(|_| unreadable())?
            .len();
        if size > MAX_RECORDING_BYTES {
            return Err(AppError::InvalidInput(format!(
                "Couldn't read \"{name}\" (over 500 MB)."
            )));
        }
        // Windows opens the file itself, from the path it was attached by (the Mac streams
        // only the sound through SpeechAnalyzer, `LocalContext.swift:822`).
        let heard = tokio::runtime::Handle::current()
            .block_on(media_transcript::read(powershell, path))
            .map_err(|why| {
                AppError::InvalidInput(format!("Couldn't transcribe \"{name}\". {}", why.words()))
            })?;
        if heard.phrases.is_empty() {
            return Err(AppError::InvalidInput(format!(
                "Windows Speech found no words in \"{name}\"."
            )));
        }
        let with_hours = heard.seconds >= 3600.0;
        let lines: Vec<String> = heard
            .phrases
            .iter()
            .map(|(at, words)| format!("[{}] {words}", timestamp(*at, with_hours)))
            .collect();
        let length = length_words(heard.seconds);
        let (kind, heading, scope, badge) = if video {
            (
                ChatAttachmentKind::Video,
                "Video audio-track transcript",
                "audio track transcription only",
                "Audio track",
            )
        } else {
            (
                ChatAttachmentKind::Audio,
                "Audio transcript",
                "transcription only",
                "Transcript",
            )
        };
        let locale = &heard.locale;
        let (text, truncated) = clamp_text(
            &format!(
                "{heading}: {name} ({length}, {locale}, Windows Speech, {scope}; no translation or speaker labels)\n\n{}",
                lines.join("\n")
            ),
            MAX_TRANSCRIPT_CHARACTERS,
        );
        return Ok(ChatAttachment {
            name,
            text,
            truncated,
            kind,
            detail: Some(format!("{length} · {badge}")),
            image_data_base64: None,
            image_mime_type: None,
        });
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
        let (mime, (width, height), b64) = inspect_image_attachment(&extension, &bytes)
            .map_err(|reason| AppError::InvalidInput(format!("Couldn't read \"{name}\" ({reason}).")))?;
        let dims = format!("{width}×{height}");
        // The text in the photo goes beside it, as Chat on the Mac reads one
        // (`LocalContext.swift:633`), whose reader also gives nothing when it fails (`:807`).
        let seen = read_pictures(powershell, &bytes, None)
            .inspect_err(note_unread)
            .map(|texts| texts.concat())
            .unwrap_or_default();
        let (text, truncated) = if seen.is_empty() {
            (String::new(), false)
        } else {
            clamp_text(
                &format!(
                    "Image: {name} ({dims})\nExtracted content (on-device document OCR):\n{seen}"
                ),
                MAX_CHARACTERS,
            )
        };
        let badge = if text.is_empty() { "Photo" } else { "Text" };
        return Ok(ChatAttachment {
            name,
            text,
            truncated,
            kind: ChatAttachmentKind::Image,
            detail: Some(format!("{dims} · {badge}")),
            image_data_base64: Some(b64),
            image_mime_type: Some(mime),
        });
    }

    if extension == "pdf" {
        let pages = read_pdf_pages(&bytes, MAX_CHARACTERS).map_err(|reason| {
            AppError::InvalidInput(format!("Couldn't read \"{name}\" ({reason})."))
        })?;
        // Pages with little or no text of their own are read as pictures (`LocalContext.swift:515`).
        let to_read = pages.to_read();
        let seen = if to_read.is_empty() {
            Ok(Vec::new())
        } else {
            read_pictures(powershell, &bytes, Some(&to_read))
                .inspect_err(note_unread)
                .map(|texts| to_read.iter().copied().zip(texts).collect())
        };
        let (text, truncated) = clamp_text(
            &pages.join(seen.as_deref().unwrap_or_default(), MAX_CHARACTERS),
            MAX_CHARACTERS,
        );
        if text.is_empty() {
            return Err(match seen {
                Err(unread) => AppError::InvalidInput(format!(
                    "Couldn't read the pages in \"{name}\". {}",
                    unread.words()
                )),
                Ok(_) => empty_err(),
            });
        }
        let page_count = pages.total;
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
        let (text, truncated) = clamp_text(&extracted, MAX_CHARACTERS);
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
    let (text, truncated) = clamp_text(&decoded, MAX_CHARACTERS);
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::TempDirGuard;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    /// Stands in for Windows PowerShell: keeps its arguments, environment and input, and
    /// answers as the reader script does.
    const STUB: &str = "#!/bin/sh\n\
        cd \"$(dirname \"$0\")\"\n\
        printf '%s\\0' \"$@\" > args\n\
        printf '%s' \"${CLOAK_PDF_PAGES-unset}\" > pages\n\
        env > environment\n\
        cat > input\n\
        printf '[\"  Words on the page  \"]'\n";

    /// Stands in for Windows PowerShell running the recording reader: keeps its arguments,
    /// environment and input, and says a 3-second recording with one phrase at 1.2 seconds.
    const RECORDING_STUB: &str = "#!/bin/sh\n\
        cd \"$(dirname \"$0\")\"\n\
        printf '%s\\0' \"$@\" > args\n\
        printf '%s' \"$CLOAK_MEDIA_PATH\" > recording\n\
        env > environment\n\
        cat > input\n\
        printf '30000000 en-US\\n12000000 Words in the recording\\n'\n";

    /// A file name and a folder name that a shell or PowerShell would run.
    const HOSTILE: &str = "'; Remove-Item -Recurse $HOME; \"$(Get-Date)\" & calc #";
    const HOSTILE_FOLDER: &str = "$(touch pwned); `whoami`";

    /// `program` written into `dir` as a stand-in for Windows PowerShell.
    fn stand_in(dir: &Path, program: &str) -> std::path::PathBuf {
        let stub = dir.join("powershell");
        std::fs::write(&stub, program).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        stub
    }

    /// The arguments Windows PowerShell gets to run `script`, each ended by a NUL.
    fn command(script: &str) -> Vec<u8> {
        ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script]
            .iter()
            .flat_map(|arg| arg.bytes().chain([0]))
            .collect()
    }

    /// A one-page PDF whose page has no text of its own, as a scanned page has none.
    fn scanned_pdf() -> Vec<u8> {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>",
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n{object}\nendobj\n", index + 1).bytes());
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for offset in offsets {
            pdf.extend(format!("{offset:010} 00000 n \n").bytes());
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        pdf
    }

    /// The start of a 1×1 PNG, as far as its size.
    fn photo() -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        png.extend(b"IHDR");
        png.extend([0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
        png
    }

    /// A file's name and folder reach Windows PowerShell nowhere: it gets the fixed reader
    /// script as its command, the page numbers alone in `CLOAK_PDF_PAGES`, and the file on
    /// its input.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hostile_file_name_never_reaches_powershell() {
        let dir = TempDirGuard::new("picture-text");
        let stub = stand_in(dir.path(), STUB);
        let folder = dir.path().join(HOSTILE_FOLDER);
        std::fs::create_dir(&folder).unwrap();
        let command = command(include_str!("picture-text.ps1"));

        for (extension, bytes, pages) in [("pdf", scanned_pdf(), "0"), ("png", photo(), "unset")] {
            let path = folder.join(format!("{HOSTILE}.{extension}"));
            std::fs::write(&path, &bytes).unwrap();
            let program = stub.clone();
            let attachment = tokio::task::spawn_blocking(move || read(&path, Some(&program)))
                .await
                .unwrap()
                .unwrap();
            assert!(
                attachment.text.ends_with("\nWords on the page"),
                "{}",
                attachment.text
            );
            assert_eq!(std::fs::read(dir.path().join("args")).unwrap(), command);
            assert_eq!(
                std::fs::read_to_string(dir.path().join("pages")).unwrap(),
                pages
            );
            assert_eq!(std::fs::read(dir.path().join("input")).unwrap(), bytes);
            let environment = std::fs::read_to_string(dir.path().join("environment")).unwrap();
            assert!(!environment.contains(HOSTILE) && !environment.contains("whoami"));
        }
    }

    /// A recording's name and folder reach Windows PowerShell only as the value of
    /// `CLOAK_MEDIA_PATH`, which the reader script opens as a file: its command is the fixed
    /// reader script, its input is empty, and no other setting carries them.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_hostile_recording_name_never_reaches_a_command_line() {
        let dir = TempDirGuard::new("media-transcript");
        let stub = stand_in(dir.path(), RECORDING_STUB);
        let folder = dir.path().join(HOSTILE_FOLDER);
        std::fs::create_dir(&folder).unwrap();

        for extension in ["m4a", "mp4"] {
            let path = folder.join(format!("{HOSTILE}.{extension}"));
            std::fs::write(&path, b"a recording").unwrap();
            let (attached, program) = (path.clone(), stub.clone());
            let attachment = tokio::task::spawn_blocking(move || read(&attached, Some(&program)))
                .await
                .unwrap()
                .unwrap();
            assert!(
                attachment.text.ends_with(")\n\n[00:01] Words in the recording"),
                "{}",
                attachment.text
            );
            assert_eq!(
                std::fs::read(dir.path().join("args")).unwrap(),
                command(include_str!("media-transcript.ps1"))
            );
            assert_eq!(
                std::fs::read(dir.path().join("recording")).unwrap(),
                path.as_os_str().as_bytes()
            );
            assert!(std::fs::read(dir.path().join("input")).unwrap().is_empty());
            let environment = std::fs::read_to_string(dir.path().join("environment")).unwrap();
            for setting in environment.lines() {
                assert!(
                    setting.starts_with("CLOAK_MEDIA_PATH=")
                        || !(setting.contains(HOSTILE) || setting.contains("whoami")),
                    "{setting}"
                );
            }
        }
    }
}
