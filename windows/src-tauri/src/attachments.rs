//! Local-only Chat attachments (text, PDF + OCR, RTF/DOCX/ODT, images + OCR, audio/video
//! transcription via Windows PowerShell WinRT/Speech) and offline workspace translation.

use std::{fs::File, io::Read, path::{Path, PathBuf}, process::Stdio, time::Duration};
use cloak_core::{
    DoorRoute, ProcessJobObject, extract_docx_text, extract_odt_text, extract_rtf_text,
    inspect_image_attachment, read_pdf_pages,
};
use cloak_door::LocalLoopbackClient;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use crate::contract::{ChatAttachment, ChatAttachmentKind, ChatHistoryMessage, ChatRole, ChatTurnRequest};
use crate::{AppError, extract_assistant_text, noted, platform_io, session_log};

const MAX_CHARACTERS: usize = 12_000;
const MAX_TRANSCRIPT_CHARACTERS: usize = 48_000;
const MAX_FILE_BYTES: u64 = 25 * 1024 * 1024;
const MAX_RECORDING_BYTES: u64 = 500 * 1024 * 1024;
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp"];
const AUDIO_EXTENSIONS: &[&str] = &["m4a", "mp3", "wav", "flac", "aac", "ogg", "opus"];
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "m4v"];
const NOT_YET_READ: &[&str] = &["heic", "heif", "tiff", "tif", "rtfd", "doc", "aiff", "aif", "caf"];
const OCR_LIMIT: Duration = Duration::from_secs(240);
const MOST_MEDIA_SECONDS: f64 = 4.0 * 3600.0;
const MEDIA_OPENING: Duration = Duration::from_secs(120);
const MAX_HELPER_STDOUT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_MEDIA_HEADER_LINE_BYTES: usize = 4_096;

#[cfg(windows)] fn powershell_path() -> Option<PathBuf> { platform_io::system_powershell().ok() }
#[cfg(not(windows))] fn powershell_path() -> Option<PathBuf> { None }
fn ps_command(powershell: &Path, script: &'static str) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(powershell);
    platform_io::configure_hidden_tokio(&mut cmd);
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script]).stdout(Stdio::piped()).stderr(Stdio::null());
    cmd
}

#[derive(Debug, PartialEq, Eq)] enum Unread { NoReader, Failed(&'static str) }
impl Unread {
    fn words(&self) -> &'static str {
        match self { Self::NoReader => "Windows can't read text in pictures in your languages. Add a language in Windows language settings.", Self::Failed(w) => w }
    }
}
async fn read_picture_text(powershell: Option<&Path>, file: &[u8], pages: Option<&[usize]>) -> Result<Vec<String>, Unread> {
    #[cfg(windows)] const START: &str = "Windows couldn't start its text reader.";
    #[cfg(not(windows))] const START: &str = "On-device image OCR isn't available on this OS yet.";
    const STOPPED: &str = "Windows' text reader stopped.";
    let mut cmd = ps_command(powershell.ok_or(Unread::Failed(START))?, include_str!("picture-text.ps1"));
    cmd.stdin(Stdio::piped());
    match pages { Some(p) => { cmd.env("CLOAK_PDF_PAGES", p.iter().map(usize::to_string).collect::<Vec<_>>().join(",")); } None => { cmd.env_remove("CLOAK_PDF_PAGES"); } }
    let mut child = cmd.spawn().map_err(|_| Unread::Failed(START))?;
    #[cfg(windows)] let _job = child.id().and_then(|pid| ProcessJobObject::attach_pid(pid).ok());
    let mut input = child.stdin.take().ok_or(Unread::Failed(STOPPED))?;
    let stdout = child.stdout.take().ok_or(Unread::Failed(STOPPED))?;
    let run = async {
        let write_stdin = async {
            input.write_all(file).await.map_err(|_| Unread::Failed(STOPPED))?;
            drop(input);
            Ok::<(), Unread>(())
        };
        let read_stdout = async {
            let mut buf = Vec::new();
            stdout.take(MAX_HELPER_STDOUT_BYTES + 1).read_to_end(&mut buf).await.map_err(|_| Unread::Failed(STOPPED))?;
            if buf.len() as u64 > MAX_HELPER_STDOUT_BYTES { return Err(Unread::Failed(STOPPED)); }
            Ok::<Vec<u8>, Unread>(buf)
        };
        let ((), out_bytes) = tokio::try_join!(write_stdin, read_stdout)?;
        let status = child.wait().await.map_err(|_| Unread::Failed(STOPPED))?;
        match status.code() { Some(0) => {} Some(2) => return Err(Unread::NoReader), _ => return Err(Unread::Failed(STOPPED)) }
        let texts: Vec<String> = serde_json::from_slice(&out_bytes).map_err(|_| Unread::Failed(STOPPED))?;
        if texts.len() != pages.map_or(1, <[usize]>::len) { return Err(Unread::Failed(STOPPED)); }
        Ok(texts.into_iter().map(|t| t.trim().to_string()).collect())
    };
    let res = tokio::time::timeout(OCR_LIMIT, run).await.map_err(|_| Unread::Failed("Windows' text reader took too long."));
    if !matches!(&res, Ok(Ok(_))) { let _ = child.start_kill(); }
    res?
}

struct Transcript { seconds: f64, locale: String, phrases: Vec<(f64, String)> }
#[derive(Debug, PartialEq, Eq)] enum Untranscribed { NoReader, Undecoded, Unmeasured, TooLong, Failed(&'static str) }
impl Untranscribed {
    fn words(&self) -> &'static str {
        match self {
            Self::NoReader => "Windows has no English speech recognition on this PC. Add it in Windows language settings.",
            Self::Undecoded => "Windows couldn't read its sound.", Self::Unmeasured => "Windows couldn't tell how long it is.",
            Self::TooLong => "It's longer than 4 hours.", Self::Failed(w) => w,
        }
    }
    fn ended(code: Option<i32>) -> Self { match code { Some(2) => Self::NoReader, Some(3) => Self::Undecoded, Some(4) => Self::Unmeasured, _ => Self::Failed("Windows Speech stopped.") } }
}
async fn read_media_transcript(powershell: Option<&Path>, recording: &Path) -> Result<Transcript, Untranscribed> {
    #[cfg(windows)] const START: &str = "Windows couldn't start its speech reader.";
    #[cfg(not(windows))] const START: &str = "On-device audio/video transcription isn't available on this OS yet.";
    const STOPPED: &str = "Windows Speech stopped.";
    let ticks = |t: &str| t.parse::<u64>().map(|v| v as f64 / 10_000_000.0).map_err(|_| Untranscribed::Failed(STOPPED));
    let mut cmd = ps_command(powershell.ok_or(Untranscribed::Failed(START))?, include_str!("media-transcript.ps1"));
    cmd.env("CLOAK_MEDIA_PATH", recording).stdin(Stdio::null());
    let mut child = cmd.spawn().map_err(|_| Untranscribed::Failed(START))?;
    let _job = child.id().and_then(|pid| ProcessJobObject::attach_pid(pid).ok()).ok_or(Untranscribed::Failed(START))?;
    let mut said = BufReader::new(child.stdout.take().ok_or(Untranscribed::Failed(STOPPED))?);
    let slow = |_| Untranscribed::Failed("Windows Speech took too long.");
    let mut first_buf = Vec::new();
    tokio::time::timeout(MEDIA_OPENING, async {
        if (&mut said).take(MAX_MEDIA_HEADER_LINE_BYTES as u64 + 1).read_until(b'\n', &mut first_buf).await.map_err(|_| Untranscribed::Failed(STOPPED))? == 0 {
            return Err(Untranscribed::ended(child.wait().await.map_err(|_| Untranscribed::Failed(STOPPED))?.code()));
        }
        if first_buf.len() > MAX_MEDIA_HEADER_LINE_BYTES { return Err(Untranscribed::Failed(STOPPED)); }
        Ok(())
    }).await.map_err(slow)??;
    let first = String::from_utf8(first_buf).map_err(|_| Untranscribed::Failed(STOPPED))?;
    let (length, locale) = first.trim_end().split_once(' ').ok_or(Untranscribed::Failed(STOPPED))?;
    let length = ticks(length)?;
    if length > MOST_MEDIA_SECONDS { return Err(Untranscribed::TooLong); }
    let mut rest_buf = Vec::new();
    tokio::time::timeout(MEDIA_OPENING + Duration::from_secs_f64(length * 2.0), async {
        (&mut said).take(MAX_HELPER_STDOUT_BYTES + 1).read_to_end(&mut rest_buf).await.map_err(|_| Untranscribed::Failed(STOPPED))?;
        if rest_buf.len() as u64 > MAX_HELPER_STDOUT_BYTES { return Err(Untranscribed::Failed(STOPPED)); }
        match child.wait().await.map_err(|_| Untranscribed::Failed(STOPPED))?.code() { Some(0) => Ok(()), c => Err(Untranscribed::ended(c)) }
    }).await.map_err(slow)??;
    let rest = String::from_utf8(rest_buf).map_err(|_| Untranscribed::Failed(STOPPED))?;
    let mut phrases = Vec::new();
    for line in rest.lines() {
        let (at, words) = line.split_once(' ').ok_or(Untranscribed::Failed(STOPPED))?;
        if !words.trim().is_empty() { phrases.push((ticks(at)?, words.trim().to_string())); }
    }
    Ok(Transcript { seconds: length, locale: locale.into(), phrases })
}

#[tauri::command]
pub async fn read_chat_attachment(path: String) -> Result<ChatAttachment, AppError> {
    let ps = powershell_path();
    tokio::task::spawn_blocking(move || read(Path::new(&path), ps.as_deref())).await?
}
fn read_pictures(ps: Option<&Path>, bytes: &[u8], pages: Option<&[usize]>) -> Result<Vec<String>, Unread> { tokio::runtime::Handle::current().block_on(read_picture_text(ps, bytes, pages)) }
fn note_unread(u: &Unread) { session_log::note("attachments", format!("text in a picture went unread: {}", u.words())); }
fn clamp_text(raw: &str, most: usize) -> (String, bool) { let t = raw.strip_prefix('\u{feff}').unwrap_or(raw).trim(); (t.chars().take(most).collect(), t.chars().count() > most) }
fn hms(seconds: f64, round: bool) -> (u64, u64, u64) { let t = if round { seconds.max(0.0).round() } else { seconds.max(0.0).floor() } as u64; (t / 3600, t % 3600 / 60, t % 60) }
fn length_words(seconds: f64) -> String { match hms(seconds, true) { (h, m, _) if h > 0 => format!("{h}h {m}m"), (0, m, s) if m > 0 => format!("{m}m {s}s"), (_, _, s) => format!("{s}s") } }
fn timestamp(seconds: f64, with_hours: bool) -> String { let (h, m, s) = hms(seconds, false); if with_hours || h > 0 { format!("{h:02}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") } }
fn text_attachment(name: String, text: String, truncated: bool, kind: ChatAttachmentKind, detail: Option<String>) -> ChatAttachment {
    ChatAttachment { name, text, truncated, kind, detail, image_data_base64: None, image_mime_type: None, video_data_uri: None }
}

pub(crate) fn chat_scan_text(
    prompt: &str,
    attachments: &[ChatAttachment],
    notes: Option<&str>,
    history: &[ChatHistoryMessage],
) -> String {
    std::iter::once(prompt)
        .chain(attachments.iter().map(|f| f.text.as_str()))
        .chain(notes)
        .chain(history.iter().flat_map(|m| {
            std::iter::once(m.sent()).chain(m.attachments.iter().map(|f| f.text.as_str()))
        }))
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(crate) fn attachments_stay_local(r: &ChatTurnRequest) -> bool {
    r.route == DoorRoute::Local
        || (r.attachments.is_empty() && r.history.iter().all(|m| m.attachments.is_empty()))
}

pub(crate) fn sent_images(attachments: &[ChatAttachment]) -> impl Iterator<Item = (&str, &str)> {
    attachments
        .iter()
        .filter(|a| a.kind == ChatAttachmentKind::Image)
        .filter_map(|a| {
            Some((
                a.image_mime_type.as_deref().unwrap_or("image/png"),
                a.image_data_base64.as_deref()?,
            ))
        })
        .take(4)
}

pub(crate) fn validate_local_image_limits(attachments: &[ChatAttachment]) -> Result<(), AppError> {
    let total = sent_images(attachments).fold(0usize, |t, (_, b)| t.saturating_add(b.len()));
    if total > 8 * 1024 * 1024 {
        return Err(AppError::InvalidInput(
            "Attached images exceed the 8 MB per-message limit.".into(),
        ));
    }
    Ok(())
}

pub(crate) fn with_attachments(content: &str, attachments: &[ChatAttachment]) -> String {
    let files: Vec<String> = attachments
        .iter()
        .filter(|f| !f.text.is_empty())
        .map(|f| {
            format!(
                "### {}{}\n{}",
                f.name,
                if f.truncated { " (truncated)" } else { "" },
                f.text
            )
        })
        .collect();
    if files.is_empty() {
        content.into()
    } else {
        format!(
            concat!(
                "[Local Context — use when relevant to answer the user's request]\n",
                "## Attached Local Files\n{}\n[/Local Context]\n\nUser message:\n{}"
            ),
            files.join("\n\n"),
            content
        )
    }
}

fn local_message_content(content: &str, attachments: &[ChatAttachment]) -> Value {
    let (text, images): (_, Vec<_>) = (
        with_attachments(content, attachments),
        sent_images(attachments).collect(),
    );
    if images.is_empty() {
        return Value::String(text);
    }
    let mut parts = vec![json!({ "type": "text", "text": text })];
    parts.extend(images.into_iter().map(|(mime, b64)| {
        json!({
            "type": "image_url",
            "image_url": { "url": format!("data:{mime};base64,{b64}") }
        })
    }));
    Value::Array(parts)
}

pub(crate) fn local_chat_messages(
    local_context: Option<&str>,
    notes: Option<&str>,
    history: &[ChatHistoryMessage],
    prompt: &str,
    attachments: &[ChatAttachment],
) -> Vec<Value> {
    let mut out = Vec::new();
    let sys = match (local_context, notes) {
        (Some(lc), Some(n)) => Some(format!("{lc}\n\n{n}")),
        (a, b) => a.or(b).map(str::to_string),
    };
    if let Some(s) = sys {
        out.push(json!({ "role": "system", "content": s }));
    }
    for m in history {
        let content = if m.role == ChatRole::User {
            local_message_content(&m.content, &m.attachments)
        } else {
            Value::String(with_attachments(&m.content, &m.attachments))
        };
        out.push(json!({ "role": m.role, "content": content }));
    }
    out.push(json!({ "role": "user", "content": local_message_content(prompt, attachments) }));
    out
}

pub(crate) fn has_inline_video(attachments: &[ChatAttachment]) -> bool {
    attachments.iter().any(|a| a.kind == ChatAttachmentKind::Video && a.video_data_uri.is_some())
}

pub(crate) async fn server_supports_inline_video(base_url: &str, model: &str) -> bool {
    let want = base_url.trim().trim_end_matches('/');
    let servers = cloak_door::discover_loopback_servers_with_custom(
        Duration::from_millis(600),
        &[want.to_string()],
    )
    .await;
    servers.into_iter().filter(|s| s.base_url.trim_end_matches('/') == want).any(|s| {
        s.target_evidence.iter().any(|ev| {
            ev.exact_model_id == model
                && (ev.advertised_capabilities.iter().any(|c| c == "video")
                    || ev.qualified_capabilities.iter().any(|c| c == "video"))
        }) || s
            .model_capabilities
            .get(model)
            .is_some_and(|caps| caps.iter().any(|c| c == "video"))
    })
}

pub(crate) async fn maybe_attach_video(
    messages: &mut [serde_json::Value],
    server_url: Option<&str>,
    model: &str,
    attachments: &[ChatAttachment],
) {
    if !has_inline_video(attachments) {
        return;
    }
    let supports_video = match server_url {
        Some(url) => server_supports_inline_video(url, model).await,
        None => false,
    };
    attach_video_to_last_user_message(messages, attachments, supports_video);
}

pub(crate) fn attach_video_to_last_user_message(
    messages: &mut [serde_json::Value],
    attachments: &[ChatAttachment],
    supports_video: bool,
) {
    let uris: Vec<&str> = attachments
        .iter()
        .filter(|a| a.kind == ChatAttachmentKind::Video)
        .filter_map(|a| a.video_data_uri.as_deref())
        .filter(|u| u.starts_with("data:video/mp4;base64,"))
        .take(2)
        .collect();
    if uris.is_empty() {
        return;
    }
    let Some(last) = messages.last_mut() else {
        return;
    };
    if !supports_video {
        let silent_only = attachments
            .iter()
            .any(|a| a.kind == ChatAttachmentKind::Video && a.text.is_empty() && a.video_data_uri.is_some());
        if silent_only && let Some(txt) = last.get("content").and_then(|v| v.as_str()).map(str::to_string) {
            let note = concat!(
                "[System note: The attached MP4 video has no audio transcript and the selected ",
                "local server does not advertise inline MP4 video decoding (use muse-inference or oMLX 0.8.8+).]"
            );
            last["content"] = serde_json::Value::String(format!("{note}\n\n{txt}"));
        }
        return;
    }
    let mut parts = match last.get("content").cloned() {
        Some(serde_json::Value::Array(arr)) => arr,
        Some(serde_json::Value::String(s)) => vec![json!({ "type": "text", "text": s })],
        _ => Vec::new(),
    };
    for uri in uris {
        parts.push(json!({ "type": "video_url", "video_url": { "url": uri } }));
    }
    last["content"] = serde_json::Value::Array(parts);
}

pub(crate) fn format_local_server_err(err: &impl std::fmt::Debug) -> String {
    let raw = format!("{err:?}");
    cloak_door::format_muse_inference_error(&raw)
        .or_else(|| cloak_door::format_omlx_error(&raw))
        .unwrap_or_else(|| "The model couldn't answer. Try again, or check it in Local Models.".into())
}

fn read(path: &Path, powershell: Option<&Path>) -> Result<ChatAttachment, AppError> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
    let (unreadable, empty_err, not_text) = (
        || AppError::InvalidInput(format!("Couldn't read \"{name}\".")),
        || AppError::InvalidInput(format!("\"{name}\" has no text.")),
        || AppError::InvalidInput(format!("\"{name}\" isn't a text file, PDF, document, photo or recording.")),
    );
    let resolved = path.canonicalize().map_err(|_| unreadable())?;
    let ext = resolved.extension().or_else(|| path.extension()).map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if NOT_YET_READ.contains(&ext.as_str()) { return Err(AppError::InvalidInput(format!("Cloak can't read \"{name}\" on this PC yet. Attach a text file, PDF, document, photo or recording."))); }
    if resolved.is_dir() { return Err(not_text()); }
    let video = VIDEO_EXTENSIONS.contains(&ext.as_str());
    if video || AUDIO_EXTENSIONS.contains(&ext.as_str()) {
        if File::open(&resolved).and_then(|f| f.metadata()).map_err(|_| unreadable())?.len() > MAX_RECORDING_BYTES { return Err(AppError::InvalidInput(format!("Couldn't read \"{name}\" (over 500 MB)."))); }
        let encoded_mp4 = if video && ext == "mp4" {
            let mut mp4_bytes = Vec::new();
            let cap = 20 * 1024 * 1024_u64;
            if File::open(&resolved).and_then(|f| f.take(cap + 1).read_to_end(&mut mp4_bytes)).is_ok()
                && mp4_bytes.len() as u64 <= cap
            {
                cloak_core::encode_mp4_data_uri(&mp4_bytes).ok()
            } else {
                None
            }
        } else {
            None
        };
        let heard_res = tokio::runtime::Handle::current().block_on(read_media_transcript(powershell, path));
        match heard_res {
            Ok(heard) if !heard.phrases.is_empty() => {
                let (with_hours, length) = (heard.seconds >= 3600.0, length_words(heard.seconds));
                let lines: Vec<String> = heard.phrases.iter().map(|(at, w)| format!("[{}] {w}", timestamp(*at, with_hours))).collect();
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
                let transcript = format!(
                    "{heading}: {name} ({length}, {}, Windows Speech, {scope}; no translation or speaker labels)\n\n{}",
                    heard.locale,
                    lines.join("\n"),
                );
                let (text, truncated) = clamp_text(&transcript, MAX_TRANSCRIPT_CHARACTERS);
                let mut att = text_attachment(name, text, truncated, kind, Some(format!("{length} · {badge}")));
                att.video_data_uri = encoded_mp4;
                return Ok(att);
            }
            _ if encoded_mp4.is_some() => {
                return Ok(ChatAttachment {
                    name, text: String::new(), truncated: false, kind: ChatAttachmentKind::Video,
                    detail: Some("MP4 video".into()), image_data_base64: None, image_mime_type: None,
                    video_data_uri: encoded_mp4,
                });
            }
            Ok(_) => return Err(AppError::InvalidInput(format!("No speech was found in \"{name}\"."))),
            Err(w) => return Err(AppError::InvalidInput(format!("Couldn't transcribe \"{name}\". {}", w.words()))),
        }
    }
    let mut bytes = Vec::new();
    File::open(&resolved).and_then(|f| f.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)).map_err(|_| unreadable())?;
    if bytes.len() as u64 > MAX_FILE_BYTES { return Err(AppError::InvalidInput(format!("Couldn't read \"{name}\" (over 25 MB)."))); }
    if IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        let (mime, (w, h), b64) = inspect_image_attachment(&ext, &bytes).map_err(|r| AppError::InvalidInput(format!("Couldn't read \"{name}\" ({r}).")))?;
        let dims = format!("{w}×{h}");
        let seen = read_pictures(powershell, &bytes, None).inspect_err(note_unread).map(|t| t.concat()).unwrap_or_default();
        let (text, truncated) = if seen.is_empty() { (String::new(), false) } else { clamp_text(&format!("Image: {name} ({dims})\nExtracted content (on-device document OCR):\n{seen}"), MAX_CHARACTERS) };
        let badge = if text.is_empty() { "Photo" } else { "Text" };
        return Ok(ChatAttachment {
            name,
            text,
            truncated,
            kind: ChatAttachmentKind::Image,
            detail: Some(format!("{dims} · {badge}")),
            image_data_base64: Some(b64),
            image_mime_type: Some(mime),
            video_data_uri: None,
        });
    }
    if ext == "pdf" {
        let pages = read_pdf_pages(&bytes, MAX_CHARACTERS).map_err(|r| AppError::InvalidInput(format!("Couldn't read \"{name}\" ({r}).")))?;
        let to_read = pages.to_read();
        let seen = if to_read.is_empty() { Ok(Vec::new()) } else { read_pictures(powershell, &bytes, Some(&to_read)).inspect_err(note_unread).map(|t| to_read.iter().copied().zip(t).collect()) };
        let (text, truncated) = clamp_text(&pages.join(seen.as_deref().unwrap_or_default(), MAX_CHARACTERS), MAX_CHARACTERS);
        if text.is_empty() { return Err(match seen { Err(u) => AppError::InvalidInput(format!("Couldn't read the pages in \"{name}\". {}", u.words())), Ok(_) => empty_err() }); }
        return Ok(text_attachment(name, text, truncated, ChatAttachmentKind::Pdf, Some(format!("{} {}", pages.total, if pages.total == 1 { "page" } else { "pages" }))));
    }
    if matches!(ext.as_str(), "rtf" | "docx" | "odt") {
        let extracted = match ext.as_str() { "rtf" => extract_rtf_text(&bytes), "docx" => extract_docx_text(&bytes), _ => extract_odt_text(&bytes) }
            .map_err(|r| if r == "no text" { empty_err() } else { unreadable() })?;
        let (text, truncated) = clamp_text(&extracted, MAX_CHARACTERS);
        if text.is_empty() { return Err(empty_err()); }
        return Ok(text_attachment(name, text, truncated, ChatAttachmentKind::Document, Some(ext.to_uppercase())));
    }
    let (text, truncated) = clamp_text(&decode(&bytes).ok_or_else(not_text)?, MAX_CHARACTERS);
    if text.is_empty() { return Err(empty_err()); }
    Ok(text_attachment(name, text, truncated, ChatAttachmentKind::Text, None))
}

fn decode(bytes: &[u8]) -> Option<String> {
    let utf16 = |b: &[u8], f: fn([u8; 2]) -> u16| (b.len() % 2 == 0).then(|| String::from_utf16(&b.as_chunks::<2>().0.iter().map(|&p| f(p)).collect::<Vec<_>>()).ok()).flatten();
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes), [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ if bytes[..bytes.len().min(4096)].contains(&0) => None,
        _ => Some(std::str::from_utf8(bytes).map(str::to_string).unwrap_or_else(|_| bytes.iter().map(|&b| char::from(b)).collect())),
    }
}

tauri_rt_cmd!(pub translate_workspace_text(text: String, from: String, to: String) -> Result<String, String>, |rt| {
    const LANGS: [&str; 6] = ["English", "French", "Spanish", "German", "Italian", "Portuguese"];
    const UNTRANSLATED: &str = "The local model could not translate. Check Local Models and try again.";
    if !LANGS.contains(&from.as_str()) || !LANGS.contains(&to.as_str()) || from == to { return Err("Choose two different supported languages.".into()); }
    if text.trim().is_empty() || text.len() > 4096 { return Err("Enter text under 4 KB.".into()); }
    let (mut revoked, status) = (rt.workspace_runs.subscribe()?, rt.managed_llama.status());
    let endpoint = status.base_url.as_deref().filter(|_| status.running).ok_or("Start an installed instruction model in Local Models to translate offline.")?;
    let client = LocalLoopbackClient::new(endpoint).map_err(noted("translation", UNTRANSLATED))?;
    let body = serde_json::to_vec(&json!({
        "model": status.model_name, "temperature": 0, "max_tokens": 1536,
        "messages": [{"role": "system", "content": format!("Translate the user's text from {from} into {to}. Return only the translation.")}, {"role": "user", "content": text}]
    })).map_err(noted("translation", "Cloak couldn't prepare this text. Try again."))?;
    let bytes = tokio::select! {
        _ = revoked.changed() => return Err("Workspace settings changed. Translate again.".into()),
        reply = client.chat_completions(&body) => reply.map_err(noted("translation", UNTRANSLATED))?,
    };
    if *revoked.borrow() || rt.managed_llama.status() != status { return Err("The local model or workspace settings changed. Translate again.".into()); }
    extract_assistant_text(&bytes).filter(|s| !s.trim().is_empty()).ok_or_else(|| "The model returned an empty translation.".into())
});

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::TempDirGuard;
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
    const STUB: &str = "#!/bin/sh\ncd \"$(dirname \"$0\")\"\nprintf '%s\\0' \"$@\" > args\nprintf '%s' \"${CLOAK_PDF_PAGES-unset}\" > pages\nenv > environment\ncat > input\nprintf '[\"  Words on the page  \"]'\n";
    const REC_STUB: &str = "#!/bin/sh\ncd \"$(dirname \"$0\")\"\nprintf '%s\\0' \"$@\" > args\nprintf '%s' \"$CLOAK_MEDIA_PATH\" > recording\nenv > environment\ncat > input\nprintf '30000000 en-US\\n12000000 Words in the recording\\n'\n";
    const HOSTILE: &str = "'; Remove-Item -Recurse $HOME; \"$(Get-Date)\" & calc #";
    const HOSTILE_FOLDER: &str = "$(touch pwned); `whoami`";

    fn stand_in(dir: &Path, program: &str) -> PathBuf {
        let s = dir.join("powershell"); std::fs::write(&s, program).unwrap(); std::fs::set_permissions(&s, std::fs::Permissions::from_mode(0o755)).unwrap(); s
    }
    fn command(script: &str) -> Vec<u8> { ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script].iter().flat_map(|a| a.bytes().chain([0])).collect() }
    fn scanned_pdf() -> Vec<u8> {
        let objs = ["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 >>", "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>"];
        let (mut pdf, mut offs) = (b"%PDF-1.4\n".to_vec(), Vec::new());
        for (i, o) in objs.iter().enumerate() { offs.push(pdf.len()); pdf.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes()); }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
        for off in offs { pdf.extend(format!("{off:010} 00000 n \n").bytes()); }
        pdf.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).bytes()); pdf
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn hostile_attachment_and_recording_names_never_reach_powershell() {
        let photo = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0].to_vec();
        let (dir, rdir) = (TempDirGuard::new("picture-text"), TempDirGuard::new("media-transcript"));
        let (stub, folder, cmd) = (stand_in(dir.path(), STUB), dir.path().join(HOSTILE_FOLDER), command(include_str!("picture-text.ps1")));
        std::fs::create_dir(&folder).unwrap();
        for (ext, bytes, pages) in [("pdf", scanned_pdf(), "0"), ("png", photo, "unset")] {
            let path = folder.join(format!("{HOSTILE}.{ext}")); std::fs::write(&path, &bytes).unwrap();
            let prog = stub.clone();
            let att = tokio::task::spawn_blocking(move || read(&path, Some(&prog))).await.unwrap().unwrap();
            assert!(att.text.ends_with("\nWords on the page"));
            assert_eq!((std::fs::read(dir.path().join("args")).unwrap(), std::fs::read_to_string(dir.path().join("pages")).unwrap(), std::fs::read(dir.path().join("input")).unwrap()), (cmd.clone(), pages.into(), bytes));
            let env = std::fs::read_to_string(dir.path().join("environment")).unwrap();
            assert!(!env.contains(HOSTILE) && !env.contains("whoami"));
        }
        let (rstub, rfolder) = (stand_in(rdir.path(), REC_STUB), rdir.path().join(HOSTILE_FOLDER));
        std::fs::create_dir(&rfolder).unwrap();
        for ext in ["m4a", "mp4"] {
            let path = rfolder.join(format!("{HOSTILE}.{ext}")); std::fs::write(&path, b"a recording").unwrap();
            let (attached, prog) = (path.clone(), rstub.clone());
            let att = tokio::task::spawn_blocking(move || read(&attached, Some(&prog))).await.unwrap().unwrap();
            assert!(att.text.ends_with(")\n\n[00:01] Words in the recording") && std::fs::read(rdir.path().join("input")).unwrap().is_empty());
            assert_eq!((std::fs::read(rdir.path().join("args")).unwrap(), std::fs::read(rdir.path().join("recording")).unwrap()), (command(include_str!("media-transcript.ps1")), path.as_os_str().as_bytes().to_vec()));
            for line in std::fs::read_to_string(rdir.path().join("environment")).unwrap().lines() { assert!(line.starts_with("CLOAK_MEDIA_PATH=") || !(line.contains(HOSTILE) || line.contains("whoami"))); }
        }
        let bomb = dir.path().join("nested-bomb.pdf");
        let mut bad = b"%PDF-1.4\n1 0 obj\n".to_vec(); bad.extend(std::iter::repeat_n(b'[', 500)); bad.extend(b"\nendobj\n");
        std::fs::write(&bomb, bad).unwrap();
        assert!(matches!(read(&bomb, None), Err(AppError::InvalidInput(_))));
    }
}
