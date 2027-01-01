//! Local Chat attachment preparation: text/code, DOCX/ODT/RTF office docs, PDF with on-device OCR
//! and unreadable-page flagging, HEIC/photo decoding + OCR, and on-device audio/video transcription.
//!
//! Original files are opened strictly read-only and never modified. Nothing here contacts the cloud.

use std::fs;
use std::io::Read as _;
#[cfg(any(target_os = "macos", windows))]
use std::io::Write as _;
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "macos", windows))]
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(target_os = "macos", windows))]
use std::sync::{Arc, Condvar, Mutex};
#[cfg(any(target_os = "macos", windows))]
use std::time::{Duration, Instant};

use cloak_core::attachments::{
    MAX_VISION_IMAGE_BYTES, MUSE_INFERENCE_MAX_MEDIA_BYTES, extract_docx_text, extract_odt_text,
    extract_rtf_text, has_wav_header, inspect_image_attachment, inspect_mp4_video_attachment,
    parse_pcm_wav_duration_secs, read_pdf_pages, validate_pdf_safety,
    validate_quicktime_or_isobmff, validate_vision_image_dimensions,
};
use cloak_core::private_inbox::is_refused_secret_file;
#[cfg(target_os = "macos")]
use cloak_core::sidecar_integrity::locate_installed_sidecar;
use cloak_core::storage::{make_owner_only_dir, open_regular_file_no_follow, reject_symlink_path};

use super::runtime::{
    LocalMediaAttachment, LocalMediaKind, ResolvedLocalModel, local_model_matches,
};
use super::{
    ChatAttachment, MAX_AGENT_ATTACHMENT_BYTES, MAX_CHAT_ATTACHMENT_BYTES,
    MAX_CHAT_ATTACHMENT_TEXT_CHARS, WorkspaceAgentState,
};
#[cfg(target_os = "macos")]
use crate::domains::host_fs_ops::is_non_symlink_executable;

/// Maximum byte size accepted for path-based local audio/video recordings (100 MiB).
pub const MAX_CHAT_MEDIA_ATTACHMENT_BYTES: u64 = 100 * 1024 * 1024;
#[cfg(any(target_os = "macos", windows))]
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(90);

pub(super) const LOCAL_IMAGE_WARNING: &str =
    "Local photo · Requires a vision model. Stays on this device.";
pub(super) const LOCAL_VIDEO_WARNING: &str =
    "Local video · Requires muse-inference or oMLX 0.8.8+. Stays on this device.";

const TEXT_EXTENSIONS: &[&str] = &[
    ".md",
    ".markdown",
    ".txt",
    ".json",
    ".toml",
    ".yaml",
    ".yml",
    ".rs",
    ".ts",
    ".tsx",
    ".js",
    ".jsx",
    ".py",
    ".swift",
    ".go",
    ".csv",
    ".tsv",
    ".xml",
    ".html",
    ".css",
    ".sql",
    ".log",
    ".ini",
    ".conf",
    ".sh",
    ".zsh",
    ".ex",
    ".exs",
    ".java",
    ".kt",
    ".rb",
    ".c",
    ".h",
    ".cpp",
    ".hpp",
];
const OFFICE_EXTENSIONS: &[&str] = &[".docx", ".odt", ".rtf"];
const IMAGE_EXTENSIONS: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".webp", ".heic", ".heif", ".gif", ".bmp", ".tif", ".tiff",
];
const AUDIO_EXTENSIONS: &[&str] = &[
    ".wav", ".m4a", ".mp3", ".aiff", ".aif", ".caf", ".flac", ".aac", ".ogg", ".opus",
];
const VIDEO_EXTENSIONS: &[&str] = &[".mp4", ".mov", ".m4v"];

/// Prepared attachment payload ready for atomic insertion into a thread under lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedLocalAttachment {
    pub filename: String,
    pub byte_len: u64,
    pub supported: bool,
    pub warning: Option<String>,
    pub text_content: Option<String>,
    /// Optional binary payload stored in `GateStore` / ephemeral media cache (vision images, MP4).
    pub media_bytes: Option<Vec<u8>>,
}

fn has_ext(filename: &str, exts: &[&str]) -> bool {
    let lower = filename.to_ascii_lowercase();
    exts.iter().any(|ext| lower.ends_with(ext))
}

pub(super) fn is_image_attachment(filename: &str) -> bool {
    has_ext(filename, IMAGE_EXTENSIONS)
}

pub(super) fn is_video_attachment(filename: &str) -> bool {
    has_ext(filename, VIDEO_EXTENSIONS)
}

pub(super) fn is_mp4_video_attachment(filename: &str) -> bool {
    has_ext(filename, &[".mp4"])
}

pub(super) fn is_audio_attachment(filename: &str) -> bool {
    has_ext(filename, AUDIO_EXTENSIONS)
}

pub(super) fn is_office_attachment(filename: &str) -> bool {
    has_ext(filename, OFFICE_EXTENSIONS)
}

pub(super) fn is_non_agent_binary_or_rich(filename: &str) -> bool {
    has_ext(filename, &[".pdf"])
        || is_office_attachment(filename)
        || is_image_attachment(filename)
        || is_audio_attachment(filename)
        || is_video_attachment(filename)
}

pub(super) fn local_media_warning(filename: &str) -> Option<&'static str> {
    if is_mp4_video_attachment(filename) {
        Some(LOCAL_VIDEO_WARNING)
    } else if is_image_attachment(filename) {
        Some(LOCAL_IMAGE_WARNING)
    } else {
        None
    }
}

pub(super) fn is_supported_attachment(filename: &str) -> (bool, Option<String>) {
    if is_non_agent_binary_or_rich(filename) || has_ext(filename, TEXT_EXTENSIONS) {
        (true, None)
    } else {
        (
            false,
            Some(
                "Unsupported file type — remove before sending or attach text, PDF, DOCX, ODT, \
                 RTF, photo, audio, or video."
                    .into(),
            ),
        )
    }
}

pub(super) fn truncate_attachment_text(raw: &str, label: &str) -> (String, Option<String>) {
    let mut chars = raw.chars();
    let text = chars
        .by_ref()
        .take(MAX_CHAT_ATTACHMENT_TEXT_CHARS)
        .collect();
    let warning = chars
        .next()
        .map(|_| format!("Truncated {label} to {MAX_CHAT_ATTACHMENT_TEXT_CHARS} characters."));
    (text, warning)
}

pub(super) fn cap_ask_attachment(att: &mut ChatAttachment) {
    if let Some(text) = &att.text_content
        && text.chars().nth(MAX_CHAT_ATTACHMENT_TEXT_CHARS).is_some()
    {
        let (text, trunc_warn) = truncate_attachment_text(text, "attachment text");
        att.text_content = Some(text);
        att.warning = merge_warnings(att.warning.take(), trunc_warn);
    }
}

fn merge_warnings(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(x), Some(y)) => Some(format!("{x} {y}")),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

fn ext_lower(filename: &str) -> String {
    Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn format_page_list(pages: &[usize]) -> String {
    pages
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_duration_label(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "local recording".into();
    }
    let total = seconds.round() as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m {s}s")
    } else {
        format!("{s}s")
    }
}

fn prepare_pdf(
    bytes: &[u8],
    cancel: &AtomicBool,
) -> Result<(bool, Option<String>, Option<String>), String> {
    validate_pdf_safety(bytes)?;
    let pages = read_pdf_pages(bytes, MAX_CHAT_ATTACHMENT_TEXT_CHARS)?;
    let sparse = pages.to_read();
    let ocr = if sparse.is_empty() {
        cloak_platform::local_media::PdfOcrOutput::default()
    } else {
        cloak_platform::local_media::ocr_pdf_pages(bytes, &sparse, cancel)
    };
    if ocr.cancelled {
        return Err("Cancelled.".into());
    }
    let joined = pages.join_with_report(
        &ocr.pages,
        &ocr.failed_pages,
        MAX_CHAT_ATTACHMENT_TEXT_CHARS,
    );
    let mut notes = Vec::new();
    if !joined.unreadable_pages.is_empty() {
        notes.push(format!(
            "No readable text on {} {}.",
            if joined.unreadable_pages.len() == 1 {
                "page"
            } else {
                "pages"
            },
            format_page_list(&joined.unreadable_pages)
        ));
    }
    if !joined.skipped_ocr_pages.is_empty() {
        notes.push(format!(
            "OCR limit reached. Skipped pages {}.",
            format_page_list(&joined.skipped_ocr_pages)
        ));
    }
    if let Some(reason) = ocr
        .unavailable_reason
        .filter(|_| !joined.unreadable_pages.is_empty())
    {
        notes.push(reason);
    }
    if joined.text.trim().is_empty() {
        let detail = if notes.is_empty() {
            format!(
                "No readable text found in this {}-page PDF after on-device OCR. \
                 Remove this file or attach a clearer scan.",
                joined.total_pages.max(1)
            )
        } else {
            format!(
                "No usable text extracted from this PDF. {} Remove before sending.",
                notes.join(" ")
            )
        };
        return Ok((false, None, Some(detail)));
    }
    let (text, trunc_warn) = truncate_attachment_text(&joined.text, "extracted PDF text");
    let note = (!notes.is_empty()).then(|| notes.join(" "));
    Ok((true, Some(text), merge_warnings(note, trunc_warn)))
}

// Extracted text, user-visible note, and optional bytes for vision-capable local models.
type ImagePreview = (Option<String>, Option<String>, Option<Vec<u8>>);

fn prepare_image(
    filename: &str,
    ext: &str,
    bytes: &[u8],
    cancel: &AtomicBool,
) -> Result<ImagePreview, String> {
    if bytes.len() > MAX_VISION_IMAGE_BYTES {
        return Err("Image exceeds the 25 MiB limit.".into());
    }
    let needs_jpeg = matches!(ext, "heic" | "heif" | "tif" | "tiff");
    let prechecked_dims = if needs_jpeg {
        None
    } else {
        Some(inspect_image_attachment(ext, bytes)?.1)
    };
    let local_photo_note = |w: u32, h: u32| {
        format!(
            "Local photo ({w}×{h}) — decoded on this device by vision-capable local models \
             (never uploaded to cloud)."
        )
    };
    match cloak_platform::local_media::decode_and_ocr_image(ext, bytes, needs_jpeg, cancel) {
        Ok(decoded) => {
            validate_vision_image_dimensions(decoded.width, decoded.height)?;
            let media_bytes = match decoded.jpeg_bytes {
                Some(jpeg) => {
                    inspect_image_attachment("jpg", &jpeg)?;
                    jpeg
                }
                None => bytes.to_vec(),
            };
            if let Some(ocr) = decoded.ocr_text {
                let raw = format!(
                    "Image: {filename} ({}×{})\nExtracted text (on-device OCR):\n{ocr}",
                    decoded.width, decoded.height
                );
                let (text, trunc) = truncate_attachment_text(&raw, "photo OCR text");
                Ok((Some(text), trunc, Some(media_bytes)))
            } else {
                Ok((
                    None,
                    Some(local_photo_note(decoded.width, decoded.height)),
                    Some(media_bytes),
                ))
            }
        }
        Err(err) if err == "Cancelled." => Err(err),
        Err(err) => {
            if needs_jpeg {
                return Err(format!(
                    "Could not decode {ext} photo \"{filename}\" on this device ({err})."
                ));
            }
            let (w, h) = match prechecked_dims {
                Some(dims) => dims,
                None => inspect_image_attachment(ext, bytes)?.1,
            };
            Ok((None, Some(local_photo_note(w, h)), Some(bytes.to_vec())))
        }
    }
}

pub(super) fn check_attachment_count(count: usize) -> Result<(), String> {
    if count > 16 {
        return Err("At most 16 attachments are allowed per message.".into());
    }
    Ok(())
}

/// Prepare one drop in order. A failed item leaves the draft unchanged.
pub fn prepare_chat_files(
    paths: &[PathBuf],
    data_dir: &Path,
) -> Result<Vec<PreparedLocalAttachment>, String> {
    check_attachment_count(paths.len())?;
    let cancel = AtomicBool::new(false);
    paths
        .iter()
        .map(|path| prepare_attachment_from_path(path, data_dir, &cancel))
        .collect()
}

/// Prepares an attachment from an on-disk path strictly read-only (off-lock, cancellable).
pub fn prepare_attachment_from_path(
    path: &Path,
    data_dir: &Path,
    cancel: &AtomicBool,
) -> Result<PreparedLocalAttachment, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled.".into());
    }
    reject_symlink_path(path).map_err(|e| format!("Attachment path rejected: {e}"))?;
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Attachment filename is empty.".to_owned())?
        .to_owned();
    if is_refused_secret_file(Path::new(&filename)) {
        return Err("Refused to attach a secret or private-key file.".into());
    }
    let is_media = is_audio_attachment(&filename) || is_video_attachment(&filename);
    let max_bytes = if is_media {
        MAX_CHAT_MEDIA_ATTACHMENT_BYTES
    } else {
        MAX_CHAT_ATTACHMENT_BYTES
    };
    let Some((mut file, meta)) = open_regular_file_no_follow(path, "attachment")
        .map_err(|e| format!("Could not read \"{filename}\": {e}"))?
    else {
        return Err(format!("\"{filename}\" is no longer present."));
    };
    let byte_len = meta.len();
    if byte_len > max_bytes {
        let mb = max_bytes / (1024 * 1024);
        return Err(format!("\"{filename}\" exceeds the {mb} MiB limit."));
    }
    let (supported, base_warning) = is_supported_attachment(&filename);
    if !supported {
        return Ok(PreparedLocalAttachment {
            filename,
            byte_len,
            supported: false,
            warning: base_warning,
            text_content: None,
            media_bytes: None,
        });
    }
    if is_audio_attachment(&filename) || is_video_attachment(&filename) {
        return prepare_media_from_path(path, &filename, byte_len, data_dir, cancel);
    }
    let mut bytes = Vec::with_capacity(byte_len as usize);
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read \"{filename}\": {e}"))?;
    prepare_attachment_from_bytes(&filename, &bytes, data_dir, cancel)
}

/// Prepares an attachment from in-memory bytes (used by byte-level APIs and tests).
pub fn prepare_attachment_from_bytes(
    filename: &str,
    bytes: &[u8],
    data_dir: &Path,
    cancel: &AtomicBool,
) -> Result<PreparedLocalAttachment, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled.".into());
    }
    let trimmed = filename.trim();
    if trimmed.is_empty() {
        return Err("Attachment filename is empty.".into());
    }
    if is_refused_secret_file(Path::new(trimmed)) {
        return Err("Refused to attach a secret or private-key file.".into());
    }
    let byte_len = bytes.len() as u64;
    if byte_len > MAX_CHAT_ATTACHMENT_BYTES {
        return Err("Attachment exceeds the 25 MiB limit.".into());
    }
    let (supported, base_warning) = is_supported_attachment(trimmed);
    if !supported {
        return Ok(PreparedLocalAttachment {
            filename: trimmed.to_owned(),
            byte_len,
            supported: false,
            warning: base_warning,
            text_content: None,
            media_bytes: None,
        });
    }
    let ext = ext_lower(trimmed);
    match ext.as_str() {
        "pdf" => {
            let (ok, text_content, warning) = prepare_pdf(bytes, cancel)?;
            Ok(PreparedLocalAttachment {
                filename: trimmed.to_owned(),
                byte_len,
                supported: ok,
                warning,
                text_content,
                media_bytes: None,
            })
        }
        "docx" => {
            let raw = extract_docx_text(bytes)
                .map_err(|e| format!("Could not read Word document \"{trimmed}\": {e}"))?;
            let (text, warning) = truncate_attachment_text(&raw, "extracted DOCX text");
            Ok(PreparedLocalAttachment {
                filename: trimmed.to_owned(),
                byte_len,
                supported: true,
                warning,
                text_content: Some(text),
                media_bytes: None,
            })
        }
        "odt" => {
            let raw = extract_odt_text(bytes)
                .map_err(|e| format!("Could not read OpenDocument \"{trimmed}\": {e}"))?;
            let (text, warning) = truncate_attachment_text(&raw, "extracted ODT text");
            Ok(PreparedLocalAttachment {
                filename: trimmed.to_owned(),
                byte_len,
                supported: true,
                warning,
                text_content: Some(text),
                media_bytes: None,
            })
        }
        "rtf" => {
            let raw = extract_rtf_text(bytes)
                .map_err(|e| format!("Could not read RTF document \"{trimmed}\": {e}"))?;
            let (text, warning) = truncate_attachment_text(&raw, "extracted RTF text");
            Ok(PreparedLocalAttachment {
                filename: trimmed.to_owned(),
                byte_len,
                supported: true,
                warning,
                text_content: Some(text),
                media_bytes: None,
            })
        }
        _ if is_image_attachment(trimmed) => {
            let (text_content, warning, media_bytes) = prepare_image(trimmed, &ext, bytes, cancel)?;
            Ok(PreparedLocalAttachment {
                filename: trimmed.to_owned(),
                byte_len,
                supported: true,
                warning,
                text_content,
                media_bytes,
            })
        }
        _ if is_audio_attachment(trimmed) || is_video_attachment(trimmed) => {
            let dir = tempfile::tempdir()
                .map_err(|e| format!("Could not create private scratch dir: {e}"))?;
            make_owner_only_dir(dir.path())
                .map_err(|e| format!("Could not secure scratch dir: {e}"))?;
            let tmp_path = dir.path().join(format!("media.{ext}"));
            fs::write(&tmp_path, bytes).map_err(|e| format!("Could not stage media bytes: {e}"))?;
            prepare_media_from_path(&tmp_path, trimmed, byte_len, data_dir, cancel)
        }
        _ => {
            let raw = std::str::from_utf8(bytes)
                .map_err(|_| "Attachment is not valid UTF-8 text.".to_owned())?;
            if bytes.len() <= MAX_AGENT_ATTACHMENT_BYTES {
                return Ok(PreparedLocalAttachment {
                    filename: trimmed.to_owned(),
                    byte_len,
                    supported: true,
                    warning: None,
                    text_content: Some(raw.to_owned()),
                    media_bytes: None,
                });
            }
            let (text, warning) = truncate_attachment_text(raw, "attachment text");
            Ok(PreparedLocalAttachment {
                filename: trimmed.to_owned(),
                byte_len,
                supported: true,
                warning,
                text_content: Some(text),
                media_bytes: None,
            })
        }
    }
}

fn prepare_media_from_path(
    path: &Path,
    filename: &str,
    byte_len: u64,
    data_dir: &Path,
    cancel: &AtomicBool,
) -> Result<PreparedLocalAttachment, String> {
    let ext = ext_lower(filename);
    let is_video = is_video_attachment(filename);
    let is_mp4 = ext == "mp4";
    let mut header_buf = vec![0u8; (byte_len as usize).min(2 * 1024 * 1024)];
    let (mut file, _) = open_regular_file_no_follow(path, "media attachment")
        .map_err(|e| format!("Could not read \"{filename}\": {e}"))?
        .ok_or_else(|| format!("\"{filename}\" is no longer present."))?;
    file.read_exact(&mut header_buf)
        .map_err(|e| format!("Could not read \"{filename}\": {e}"))?;

    let wav_duration = if ext == "wav" {
        if !has_wav_header(&header_buf) {
            return Err(format!("Unreadable WAV recording \"{filename}\"."));
        }
        parse_pcm_wav_duration_secs(&header_buf)
    } else {
        None
    };

    let mp4_media_bytes = if is_mp4 && byte_len <= MUSE_INFERENCE_MAX_MEDIA_BYTES {
        let mut full = Vec::with_capacity(byte_len as usize);
        let (mut f2, _) = open_regular_file_no_follow(path, "MP4 attachment")
            .map_err(|e| format!("Could not read \"{filename}\": {e}"))?
            .ok_or_else(|| format!("\"{filename}\" is no longer present."))?;
        f2.read_to_end(&mut full)
            .map_err(|e| format!("Could not read \"{filename}\": {e}"))?;
        inspect_mp4_video_attachment(&full)?;
        Some(full)
    } else {
        if matches!(ext.as_str(), "mov" | "m4v" | "m4a" | "mp4") && byte_len <= 2 * 1024 * 1024 {
            validate_quicktime_or_isobmff(&header_buf)?;
        }
        None
    };

    match transcribe_local_media_file(path, &ext, data_dir, cancel) {
        Ok(transcript) => {
            let dur = wav_duration
                .map(format_duration_label)
                .unwrap_or_else(|| "on-device".into());
            let kind_hdr = if is_video {
                "Video audio-track transcript"
            } else {
                "Audio transcript"
            };
            let full_text = format!(
                "{kind_hdr}: {filename} ({dur}, local on-device transcription)\n\n{transcript}"
            );
            let (text, trunc) = truncate_attachment_text(&full_text, "transcript");
            Ok(PreparedLocalAttachment {
                filename: filename.to_owned(),
                byte_len,
                supported: true,
                warning: trunc,
                text_content: Some(text),
                media_bytes: mp4_media_bytes,
            })
        }
        Err(err) if err == "Cancelled." => Err(err),
        Err(err) => {
            if let Some(mp4_bytes) = mp4_media_bytes {
                let warn = format!("{LOCAL_VIDEO_WARNING} Audio transcript unavailable ({err}).");
                return Ok(PreparedLocalAttachment {
                    filename: filename.to_owned(),
                    byte_len,
                    supported: true,
                    warning: Some(warn),
                    text_content: None,
                    media_bytes: Some(mp4_bytes),
                });
            }
            Err(err)
        }
    }
}

#[cfg(target_os = "macos")]
fn is_permission_or_availability_error(msg: &str) -> bool {
    let l = msg.to_ascii_lowercase();
    l.contains("permission")
        || l.contains("denied")
        || l.contains("restricted")
        || l.contains("timed out")
        || l.contains("not installed")
        || l.contains("unavailable")
        || l.contains("dictation")
        || l.contains("no speech was detected")
}

fn transcribe_local_media_file(
    path: &Path,
    ext: &str,
    data_dir: &Path,
    cancel: &AtomicBool,
) -> Result<String, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled.".into());
    }
    #[cfg(target_os = "macos")]
    {
        let helper = verified_dictate_helper(data_dir)?;
        match run_dictate_helper(&helper, path, cancel) {
            Ok(text) => Ok(text),
            Err(err)
                if err == "Cancelled."
                    || ext == "wav"
                    || is_permission_or_availability_error(&err) =>
            {
                Err(err)
            }
            Err(direct_err) => {
                let scratch = tempfile::tempdir()
                    .map_err(|e| format!("Could not create private audio scratch dir: {e}"))?;
                make_owner_only_dir(scratch.path())
                    .map_err(|e| format!("Could not secure audio scratch dir: {e}"))?;
                let wav_path = scratch.path().join("extracted.wav");
                cloak_platform::local_media::convert_media_to_wav_macos(path, &wav_path, cancel)
                    .map_err(|conv_err| format!("{direct_err} ({conv_err})"))?;
                run_dictate_helper(&helper, &wav_path, cancel)
            }
        }
    }
    #[cfg(windows)]
    {
        let _ = data_dir;
        if ext != "wav" {
            return Err(format!(
                "Offline .{ext} transcription is not yet available on Windows; attach a PCM WAV \
                 recording or use macOS Apple Speech."
            ));
        }
        transcribe_wav_windows(path, cancel)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (path, ext, data_dir);
        Err(
            "On-device audio/video transcription requires macOS Apple Speech or Windows Speech \
             (cloud speech is never used)."
                .into(),
        )
    }
}

#[cfg(target_os = "macos")]
fn verified_dictate_helper(data_dir: &Path) -> Result<PathBuf, String> {
    let found = cloak_core::env_override_binary("CLOAK_DICTATION_BIN")
        .filter(|p| is_non_symlink_executable(p))
        .or_else(|| {
            cfg!(debug_assertions)
                .then(|| data_dir.join("bin").join("cloak-dictate"))
                .filter(|p| is_non_symlink_executable(p))
        })
        .or_else(|| {
            locate_installed_sidecar(
                "CLOAK_DICTATION_BIN",
                &["cloak-dictate"],
                &["../Helpers", "../MacOS", "binaries", ""],
                &[""],
                &[],
                false,
            )
            .filter(|p| is_non_symlink_executable(p))
        })
        .ok_or_else(|| {
            "On-device Apple Speech helper (cloak-dictate) is not installed in this build \
             (cloud speech is never used)."
                .to_owned()
        })?;
    reject_symlink_path(&found).map_err(|e| format!("On-device speech helper rejected: {e}"))?;
    cloak_core::verify_sidecar_before_spawn(&found)
        .map_err(|e| format!("On-device speech helper integrity check failed: {e}"))?;
    Ok(found)
}

#[cfg(target_os = "macos")]
fn run_dictate_helper(
    helper: &Path,
    media_path: &Path,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let mut cmd = Command::new(helper);
    cmd.arg("--wav").arg(media_path);
    let (ok, stdout, stderr) = run_command_cancellable(cmd, None, TRANSCRIBE_TIMEOUT, cancel)?;
    if !ok {
        let msg = String::from_utf8_lossy(&stderr).trim().to_owned();
        return Err(if msg.is_empty() {
            "On-device speech helper could not transcribe this recording.".into()
        } else {
            msg
        });
    }
    let text = String::from_utf8(stdout)
        .map_err(|_| "On-device speech helper returned unreadable UTF-8.".to_owned())?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("No speech was detected in this recording.".into());
    }
    Ok(trimmed.to_owned())
}

#[cfg(windows)]
fn transcribe_wav_windows(wav_path: &Path, cancel: &AtomicBool) -> Result<String, String> {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const PS1: &str = concat!(
        "$ErrorActionPreference = 'Stop'\n",
        "try {\n",
        "  Add-Type -AssemblyName System.Speech\n",
        "  [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)\n",
        "  $audio = New-Object System.IO.MemoryStream\n",
        "  [Console]::OpenStandardInput().CopyTo($audio)\n",
        "  $audio.Position = 0\n",
        "  $english = [System.Speech.Recognition.SpeechRecognitionEngine]::InstalledRecognizers() |\n",
        "    Where-Object { $_.Culture.TwoLetterISOLanguageName -eq 'en' } | Select-Object -First 1\n",
        "  if (-not $english) { exit 2 }\n",
        "  $engine = New-Object System.Speech.Recognition.SpeechRecognitionEngine($english)\n",
        "  $engine.LoadGrammar((New-Object System.Speech.Recognition.DictationGrammar))\n",
        "  $engine.SetInputToWaveStream($audio)\n",
        "  Register-ObjectEvent -InputObject $engine -EventName SpeechRecognized -SourceIdentifier 'CloakPhrase' | Out-Null\n",
        "  Register-ObjectEvent -InputObject $engine -EventName RecognizeCompleted -SourceIdentifier 'CloakFinished' | Out-Null\n",
        "  $engine.RecognizeAsync([System.Speech.Recognition.RecognizeMode]::Multiple)\n",
        "  do {\n",
        "    $event = Wait-Event\n",
        "    Remove-Event -EventIdentifier $event.EventIdentifier\n",
        "    if ($event.SourceIdentifier -eq 'CloakPhrase') {\n",
        "      [Console]::WriteLine($event.SourceEventArgs.Result.Text)\n",
        "    }\n",
        "  } until ($event.SourceIdentifier -eq 'CloakFinished')\n",
        "  if ($event.SourceEventArgs.Error -or $event.SourceEventArgs.Cancelled) { exit 1 }\n",
        "  $engine.Dispose(); $audio.Dispose()\n",
        "} catch { exit 1 }\n"
    );
    let mut data = Vec::new();
    let (mut f, _) = open_regular_file_no_follow(wav_path, "WAV recording")
        .map_err(|e| format!("Could not read WAV recording: {e}"))?
        .ok_or_else(|| "WAV recording is no longer present.".to_owned())?;
    f.read_to_end(&mut data)
        .map_err(|e| format!("Could not read WAV recording: {e}"))?;
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let ps = root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut cmd = Command::new(ps);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", PS1]);
    cmd.creation_flags(CREATE_NO_WINDOW);
    let (ok, stdout, _) = run_command_cancellable(cmd, Some(&data), TRANSCRIBE_TIMEOUT, cancel)?;
    if !ok {
        return Err(
            "Offline Windows Speech could not transcribe this WAV. Check Windows speech settings."
                .into(),
        );
    }
    let text = String::from_utf8(stdout)
        .map_err(|_| "Windows Speech returned unreadable text.".to_owned())?;
    let cleaned = text.trim().trim_start_matches('\u{feff}').trim();
    if cleaned.is_empty() {
        return Err("Windows Speech found no words in this recording.".into());
    }
    Ok(cleaned.to_owned())
}

#[cfg(any(target_os = "macos", windows))]
fn run_command_cancellable(
    mut cmd: Command,
    stdin_bytes: Option<&[u8]>,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<(bool, Vec<u8>, Vec<u8>), String> {
    cmd.stdin(if stdin_bytes.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not launch local transcription helper: {e}"))?;
    let writer = stdin_bytes.map(|bytes| {
        let owned = bytes.to_vec();
        let mut stdin = child.stdin.take();
        std::thread::spawn(move || {
            if let Some(mut s) = stdin.take() {
                let _ = s.write_all(&owned);
            }
        })
    });
    let stdout_eof = Arc::new((Mutex::new(false), Condvar::new()));
    let out_reader = child.stdout.take().map(|mut r| {
        let signal = Arc::clone(&stdout_eof);
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            let (lock, cv) = &*signal;
            *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cv.notify_one();
            buf
        })
    });
    let err_reader = child.stderr.take().map(|mut r| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            buf
        })
    });
    let deadline = Instant::now() + timeout;
    let mut backoff = Duration::from_millis(2);
    let mut saw_eof = false;
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = writer {
                let _ = h.join();
            }
            if let Some(h) = out_reader {
                let _ = h.join();
            }
            if let Some(h) = err_reader {
                let _ = h.join();
            }
            return Err("Cancelled.".into());
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("Timed out transcribing recording on this device.".into());
                }
                let wait = backoff.min(remaining);
                if !saw_eof {
                    let (lock, cv) = &*stdout_eof;
                    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    let done = if *guard {
                        true
                    } else {
                        let (g, _) = cv
                            .wait_timeout(guard, wait)
                            .unwrap_or_else(|e| e.into_inner());
                        *g
                    };
                    if done {
                        saw_eof = true;
                        backoff = Duration::from_millis(1);
                    } else {
                        backoff = (backoff * 2).min(Duration::from_millis(40));
                    }
                } else {
                    std::thread::sleep(wait);
                    backoff = (backoff * 2).min(Duration::from_millis(40));
                }
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Local transcription failed: {e}"));
            }
        }
    };
    if let Some(h) = writer {
        let _ = h.join();
    }
    let stdout = out_reader.and_then(|h| h.join().ok()).unwrap_or_default();
    let stderr = err_reader.and_then(|h| h.join().ok()).unwrap_or_default();
    Ok((status.success(), stdout, stderr))
}

fn selected_local_supports_vision(
    route_id: &str,
    model_id: Option<&str>,
    model_name: &str,
    live_local_models: &[ResolvedLocalModel],
) -> bool {
    if route_id.eq_ignore_ascii_case("external_local") {
        return true;
    }
    live_local_models
        .iter()
        .find(|m| {
            local_model_matches(
                model_id,
                model_name,
                model_id.unwrap_or(model_name),
                &m.picker.model_id,
                &m.picker.manifest_name,
                &m.picker.display_name,
            )
        })
        .is_some_and(|m| m.mmproj_path.is_some())
}

/// Collects multimodal image/MP4 payloads for local Ask dispatch while letting text-only local
/// models answer from on-device OCR or audio-track transcripts without spurious multimodal errors.
pub(super) fn build_local_media_attachments(
    turn_attachments: &[ChatAttachment],
    route_id: &str,
    model_id: Option<&str>,
    model_name: &str,
    live_local_models: &[ResolvedLocalModel],
    wa: &WorkspaceAgentState,
) -> Option<Vec<LocalMediaAttachment>> {
    let supports_vision =
        selected_local_supports_vision(route_id, model_id, model_name, live_local_models);
    let is_external = route_id.eq_ignore_ascii_case("external_local");
    let mut out = Vec::new();
    for att in turn_attachments.iter().filter(|a| a.supported) {
        if is_image_attachment(&att.filename) {
            if att.text_content.is_some() && !supports_vision {
                continue;
            }
            let blob_ref = att.blob_ref.as_deref()?;
            let bytes = wa.lookup_media_blob(blob_ref)?.to_vec();
            let ext = ext_lower(&att.filename);
            let wire_ext = if matches!(ext.as_str(), "heic" | "heif" | "tif" | "tiff") {
                "jpg".to_owned()
            } else if ext.is_empty() {
                "png".to_owned()
            } else {
                ext
            };
            out.push(LocalMediaAttachment {
                filename: att.filename.clone(),
                kind: LocalMediaKind::Image { ext: wire_ext },
                bytes,
            });
        } else if is_mp4_video_attachment(&att.filename) {
            if att.text_content.is_some() && !is_external {
                continue;
            }
            let blob_ref = att.blob_ref.as_deref()?;
            let bytes = wa.lookup_media_blob(blob_ref)?.to_vec();
            out.push(LocalMediaAttachment {
                filename: att.filename.clone(),
                kind: LocalMediaKind::VideoMp4,
                bytes,
            });
        } else if att.text_content.is_none() {
            return None;
        }
    }
    Some(out)
}
