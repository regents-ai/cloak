use super::{CloakRuntime, dispatch_local_loopback, noted};
use crate::contract::ResponseEffort;
use cloak_core::SecretStore;
use cloak_door::is_loopback_url;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{path::Path, sync::Arc};
use tauri::State;
use uuid::Uuid;

type Result<T> = std::result::Result<T, String>;

const NO_LOCAL_MODEL: &str = "Download a local model in Local Models to summarize offline.";
const NOTES_UNREADABLE: &str =
    "Cloak couldn't read your voice notes. Restart Cloak, then try again.";
const UNSAVED: &str = "Cloak couldn't save this voice note. Try again.";
const SUMMARY_UNSAVED: &str = "Cloak couldn't save the summary. Try again.";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceNote {
    id: Uuid,
    title: String,
    created: String,
    duration_seconds: f64,
    source: Source,
    transcript: String,
    local_summary: Option<String>,
    action_items: Vec<String>,
    model_used: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    LiveMic,
    ImportedAudio,
}

fn database(root: &Path) -> Result<Connection> {
    let db = Connection::open(root.join("voice-inbox.sqlite3"))
        .map_err(noted("voice", NOTES_UNREADABLE))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS voice_notes (id TEXT PRIMARY KEY, sealed BLOB NOT NULL)",
    )
    .map_err(noted("voice", NOTES_UNREADABLE))?;
    Ok(db)
}

fn read_note(root: &Path, id: Uuid, sealed: &[u8]) -> Result<VoiceNote> {
    let bytes = SecretStore::new(root)
        .unprotect(sealed, format!("regents-cloak/voice/v1/{id}").as_bytes())
        .map_err(|_| "Windows could not unlock this voice note.")?;
    serde_json::from_slice(&bytes).map_err(|_| "The saved voice note is unreadable.".into())
}

fn read_saved(db: &Connection, root: &Path, id: Uuid) -> Result<VoiceNote> {
    let sealed: Vec<u8> = db
        .query_row(
            "SELECT sealed FROM voice_notes WHERE id=?1",
            [id.to_string()],
            |r| r.get(0),
        )
        .map_err(|_| "This voice note is unavailable.")?;
    read_note(root, id, &sealed)
}

fn seal_note(root: &Path, note: &VoiceNote) -> Result<Vec<u8>> {
    let plain = serde_json::to_vec(note).map_err(noted("voice", UNSAVED))?;
    SecretStore::new(root)
        .protect(
            &plain,
            format!("regents-cloak/voice/v1/{}", note.id).as_bytes(),
        )
        .map_err(|_| "Windows could not protect this voice note.".into())
}

#[tauri::command]
pub fn list_voice_notes(runtime: State<'_, Arc<CloakRuntime>>) -> Result<Vec<VoiceNote>> {
    let root = &runtime.data_dir;
    let db = database(root)?;
    let mut q = db
        .prepare("SELECT id, sealed FROM voice_notes ORDER BY rowid DESC")
        .map_err(noted("voice", NOTES_UNREADABLE))?;
    let mut rows = q.query([]).map_err(noted("voice", NOTES_UNREADABLE))?;
    let mut notes = Vec::new();
    while let Some(row) = rows.next().map_err(noted("voice", NOTES_UNREADABLE))? {
        let id: String = row.get(0).map_err(noted("voice", NOTES_UNREADABLE))?;
        let sealed: Vec<u8> = row.get(1).map_err(noted("voice", NOTES_UNREADABLE))?;
        notes.push(read_note(
            root,
            Uuid::parse_str(&id).map_err(noted("voice", NOTES_UNREADABLE))?,
            &sealed,
        )?);
    }
    Ok(notes)
}

#[tauri::command]
pub fn save_voice_transcript(
    runtime: State<'_, Arc<CloakRuntime>>,
    id: Uuid,
    title: String,
    duration_seconds: f64,
    source: Source,
    transcript: String,
) -> Result<VoiceNote> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 256 {
        return Err("Give the voice note a title under 256 characters.".into());
    }
    if !duration_seconds.is_finite() || duration_seconds < 0.0 {
        return Err("The recording length is unreadable.".into());
    }
    if transcript.trim().is_empty() || transcript.len() > 128_000 {
        return Err("The transcript is empty or over 128 KB.".into());
    }
    let root = &runtime.data_dir;
    let note = VoiceNote {
        id,
        title: title.to_owned(),
        created: chrono::Utc::now().to_rfc3339(),
        duration_seconds,
        source,
        transcript,
        local_summary: None,
        action_items: Vec::new(),
        model_used: None,
    };
    let mut db = database(root)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(noted("voice", UNSAVED))?;
    let existing: Option<Vec<u8>> = tx
        .query_row(
            "SELECT sealed FROM voice_notes WHERE id=?1",
            [id.to_string()],
            |r| r.get(0),
        )
        .optional()
        .map_err(noted("voice", UNSAVED))?;
    if let Some(bytes) = existing {
        let saved = read_note(root, id, &bytes)?;
        if saved.transcript == note.transcript {
            return Ok(saved);
        }
        return Err("A different transcript was already saved for this recording.".into());
    }
    tx.execute(
        "INSERT INTO voice_notes (id,sealed) VALUES (?1,?2)",
        params![id.to_string(), seal_note(root, &note)?],
    )
    .map_err(noted("voice", UNSAVED))?;
    tx.commit().map_err(noted("voice", UNSAVED))?;
    Ok(note)
}

#[tauri::command]
pub async fn summarize_voice_note(
    runtime: State<'_, Arc<CloakRuntime>>,
    id: Uuid,
) -> Result<VoiceNote> {
    summarize(&runtime, id).await
}

/// Summarizes a note the way the Mac does, through Chat's Local AI alone: the server on
/// this PC chosen in Local Models, or else the built-in model while it runs.
async fn summarize(runtime: &CloakRuntime, id: Uuid) -> Result<VoiceNote> {
    let root = &runtime.data_dir;
    let note = read_saved(&database(root)?, root, id)?;
    let mut cfg = runtime.door_state.config();
    let ready = match cfg.local_server_url.as_deref() {
        Some(url) => is_loopback_url(url),
        None => runtime.managed_llama.base_url().is_some(),
    };
    if !ready {
        return Err(NO_LOCAL_MODEL.into());
    }
    cfg.response_effort = ResponseEffort::Low;
    let messages = [json!({
        "role": "user",
        "content": summary_prompt(&note.transcript, &note.title),
    })];
    let answer =
        dispatch_local_loopback(runtime, &cfg, &cfg.default_model, &messages, 0, |_| {}).await;
    if answer.failure.is_some() {
        return Err(answer.reply);
    }
    let (summary, action_items) = parse_summary(&answer.reply);
    let mut db = database(root)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(noted("voice", SUMMARY_UNSAVED))?;
    let mut note = read_saved(&tx, root, id)?;
    note.local_summary = Some(summary);
    note.action_items = action_items;
    note.model_used = Some(answer.model);
    tx.execute(
        "UPDATE voice_notes SET sealed=?2 WHERE id=?1",
        params![id.to_string(), seal_note(root, &note)?],
    )
    .map_err(noted("voice", SUMMARY_UNSAVED))?;
    tx.commit().map_err(noted("voice", SUMMARY_UNSAVED))?;
    Ok(note)
}

/// The Mac's `VoiceNoteSummarizer.prompt`.
fn summary_prompt(transcript: &str, title: &str) -> String {
    let capped: String = transcript.trim().chars().take(32_000).collect();
    format!(
        "Summarize the following offline voice note / meeting transcript (\"{title}\") strictly from the text provided.\n\
         Respond in exactly this format:\n\
         \n\
         Summary:\n\
         <2-4 concise sentences capturing key decisions and points>\n\
         \n\
         Action Items:\n\
         - <action item 1>\n\
         - <action item 2>\n\
         (If there are no action items, write \"- None\".)\n\
         \n\
         Transcript:\n\
         {capped}"
    )
}

/// The Mac's `VoiceNoteSummarizer.parse`: the summary and the action items.
fn parse_summary(response: &str) -> (String, Vec<String>) {
    let trimmed = response.trim();
    if trimmed.is_empty() {
        return (String::new(), Vec::new());
    }
    let mut summary = Vec::new();
    let mut items = Vec::new();
    let mut in_actions = false;
    for line in trimmed.lines().map(str::trim) {
        let lower = line.to_lowercase();
        let trailing = line.split_once(':').map_or("", |(_, rest)| rest.trim());
        if lower.starts_with("action items:")
            || matches!(
                lower.as_str(),
                "## action items" | "**action items:**" | "**action items**"
            )
        {
            in_actions = true;
            if !trailing.is_empty() && !trailing.eq_ignore_ascii_case("none") && trailing != "-" {
                items.push(clean_bullet(trailing));
            }
        } else if lower.starts_with("summary:")
            || matches!(
                lower.as_str(),
                "## summary" | "**summary:**" | "**summary**"
            )
        {
            in_actions = false;
            if !trailing.is_empty() {
                summary.push(trailing);
            }
        } else if in_actions {
            let item = clean_bullet(line);
            if !item.is_empty() && !matches!(item.to_lowercase().as_str(), "none" | "none.") {
                items.push(item);
            }
        } else if !line.is_empty() {
            summary.push(line);
        }
    }
    let joined = summary.join(" ");
    let summary = joined.trim();
    let summary = if summary.is_empty() { trimmed } else { summary };
    (summary.to_owned(), items)
}

fn clean_bullet(line: &str) -> String {
    let line = line.trim();
    ["- [ ] ", "- [x] ", "- ", "* ", "• "]
        .iter()
        .find_map(|prefix| line.strip_prefix(prefix))
        .unwrap_or(line)
        .trim()
        .to_owned()
}

#[tauri::command]
pub fn delete_voice_note(runtime: State<'_, Arc<CloakRuntime>>, id: Uuid) -> Result<()> {
    let root = &runtime.data_dir;
    let db = database(root)?;
    db.execute("DELETE FROM voice_notes WHERE id=?1", [id.to_string()])
        .map_err(noted(
            "voice",
            "Cloak couldn't delete this voice note. Try again.",
        ))?;
    Ok(())
}

#[cfg(windows)]
pub(crate) fn system_powershell() -> Result<std::path::PathBuf> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }
    use std::os::windows::ffi::OsStringExt;
    let mut dir = vec![0u16; 32768];
    let n = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
    if n == 0 || n >= dir.len() {
        return Err("Windows system tools are unavailable.".into());
    }
    Ok(
        std::path::PathBuf::from(std::ffi::OsString::from_wide(&dir[..n]))
            .join("WindowsPowerShell/v1.0/powershell.exe"),
    )
}

#[tauri::command]
pub async fn transcribe_voice_wav(request: tauri::ipc::Request<'_>) -> Result<String> {
    use std::borrow::Cow;
    const LIMIT: usize = 32 * 1024 * 1024;
    let invalid = || "Choose a PCM WAV recording under 32 MB.".to_string();
    let data: Cow<'_, [u8]> = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) if bytes.len() <= LIMIT => Cow::Borrowed(bytes),
        // WebView2's postMessage fallback serializes a typed array as a JSON array.
        tauri::ipc::InvokeBody::Json(serde_json::Value::Array(items)) if items.len() <= LIMIT => {
            let bytes = items
                .iter()
                .map(|item| {
                    item.as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or_else(invalid)
                })
                .collect::<Result<Vec<u8>>>()?;
            Cow::Owned(bytes)
        }
        _ => return Err(invalid()),
    };
    if !data.starts_with(b"RIFF") || data.get(8..12) != Some(b"WAVE") {
        return Err(invalid());
    }
    #[cfg(windows)]
    {
        use std::process::Stdio;
        use tokio::io::AsyncWriteExt;
        let mut command = tokio::process::Command::new(system_powershell()?);
        command.creation_flags(0x08000000);
        let mut child = command
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("voice-transcribe.ps1"),
            ])
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Windows Speech could not start.")?;
        let mut input = child
            .stdin
            .take()
            .ok_or("Windows Speech did not accept audio.")?;
        let run = async {
            input
                .write_all(&data)
                .await
                .map_err(|_| "Windows Speech did not accept this recording.")?;
            drop(input);
            let output = child
                .wait_with_output()
                .await
                .map_err(|_| "Windows Speech stopped.")?;
            if !output.status.success() {
                return Err("Offline recognition could not process this WAV. Install English speech recognition in Windows language settings.".into());
            }
            let s = String::from_utf8(output.stdout)
                .map_err(|_| "Windows Speech returned unreadable text.")?;
            let transcript = s.trim().trim_start_matches('\u{feff}').trim();
            if transcript.is_empty() {
                return Err("Windows Speech found no words in this recording.".into());
            }
            Ok(transcript.to_owned())
        };
        return tokio::time::timeout(std::time::Duration::from_secs(240), run)
            .await
            .map_err(|_| "Offline transcription timed out. Try a shorter recording.")?;
    }
    #[cfg(not(windows))]
    Err("Windows Speech is available on Windows.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TempDirGuard;
    use cloak_core::DoorRoute;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::time::timeout;

    const LOCAL_ANSWER: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
        data: {\"choices\":[{\"delta\":{\"content\":\"Summary:\\nThe west office review is done.\\n\\nAction Items:\\n- Send the Thursday agenda\"},\"finish_reason\":\"stop\"}]}\n\n\
        data: [DONE]\n\n";

    async fn read_body(stream: &mut TcpStream) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = stream.read(&mut chunk).await.expect("read request");
            assert!(n > 0, "the request ended early");
            buf.extend_from_slice(&chunk[..n]);
            let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                continue;
            };
            let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
            let length: usize = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .map(|value| value.trim().parse().expect("content length"))
                .expect("a sized request");
            while buf.len() < end + 4 + length {
                let n = stream.read(&mut chunk).await.expect("read body");
                assert!(n > 0, "the body ended early");
                buf.extend_from_slice(&chunk[..n]);
            }
            return buf[end + 4..end + 4 + length].to_vec();
        }
    }

    #[tokio::test]
    async fn a_voice_note_is_summarized_by_the_local_model_alone() {
        let tmp = TempDirGuard::new("voice-summary");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        let root = &rt.data_dir;
        let (title, transcript) = (
            "Site visit",
            "We reviewed the west office. Please send the Thursday agenda.",
        );
        let id = Uuid::new_v4();
        let note = VoiceNote {
            id,
            title: title.into(),
            created: chrono::Utc::now().to_rfc3339(),
            duration_seconds: 42.0,
            source: Source::LiveMic,
            transcript: transcript.into(),
            local_summary: None,
            action_items: Vec::new(),
            model_used: None,
        };
        database(root)
            .unwrap()
            .execute(
                "INSERT INTO voice_notes (id,sealed) VALUES (?1,?2)",
                params![id.to_string(), seal_note(root, &note).unwrap()],
            )
            .unwrap();
        // A cloud provider stands ready: chosen as the default, with its key saved.
        rt.credentials
            .lock()
            .unwrap()
            .set_near_api_key(Some("near-secret-test-key-0001".into()))
            .unwrap();

        // A server that is not plain HTTP on this PC is never contacted, and nothing is kept.
        let elsewhere = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let elsewhere_url = format!(
            "https://127.0.0.1:{}",
            elsewhere.local_addr().unwrap().port()
        );
        rt.door_state.update_config(|cfg| {
            cfg.default_route = DoorRoute::Near;
            cfg.local_server_url = Some(elsewhere_url);
        });
        assert!(summarize(&rt, id).await.is_err());
        assert!(
            timeout(Duration::from_millis(200), elsewhere.accept())
                .await
                .is_err()
        );
        let kept = read_saved(&database(root).unwrap(), root, id).unwrap();
        assert!(kept.local_summary.is_none() && kept.model_used.is_none());

        // The local model receives the note exactly once, as the summary prompt.
        let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = local.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let mut bodies = Vec::new();
            while let Ok(Ok((mut stream, _))) =
                timeout(Duration::from_millis(500), local.accept()).await
            {
                bodies.push(read_body(&mut stream).await);
                stream.write_all(LOCAL_ANSWER.as_bytes()).await.unwrap();
            }
            bodies
        });
        rt.door_state
            .update_config(|cfg| cfg.local_server_url = Some(format!("http://127.0.0.1:{port}")));
        let summarized = summarize(&rt, id).await.expect("summarized locally");
        let bodies = server.await.unwrap();
        assert_eq!(bodies.len(), 1);
        let sent: serde_json::Value = serde_json::from_slice(&bodies[0]).unwrap();
        assert_eq!(
            sent["messages"],
            json!([{ "role": "user", "content": summary_prompt(transcript, title) }])
        );
        let saved = read_saved(&database(root).unwrap(), root, id).unwrap();
        for note in [&summarized, &saved] {
            assert_eq!(
                note.local_summary.as_deref(),
                Some("The west office review is done.")
            );
            assert_eq!(note.action_items, ["Send the Thursday agenda"]);
            assert_eq!(note.model_used, Some(rt.door_state.config().default_model));
        }
    }
}
