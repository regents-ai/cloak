use super::{CloakRuntime, dispatch_local_loopback, noted};
use crate::contract::ResponseEffort;
use cloak_core::SecretStore;
use cloak_door::is_loopback_url;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::json;
use std::{path::Path, sync::Arc};
use tauri::State;
use uuid::Uuid;

type Result<T> = std::result::Result<T, String>;
const NO_LOCAL_MODEL: &str = "Download a local model in Local Models to summarize offline.";
const NOTES_UNREADABLE: &str = "Cloak couldn't read your voice notes. Restart Cloak, then try again.";
const UNSAVED: &str = "Cloak couldn't save this voice note. Try again.";
const SUMMARY_UNSAVED: &str = "Cloak couldn't save the summary. Try again.";

camel_struct!(@plain pub struct VoiceNote {
    id: Uuid, title: String, created: String, duration_seconds: f64, source: Source,
    transcript: String, local_summary: Option<String>, action_items: Vec<String>, model_used: Option<String>,
});
camel_enum!(pub enum Source { LiveMic, ImportedAudio });

fn database(root: &Path) -> Result<Connection> {
    crate::platform_io::open_sqlite(&root.join("voice-inbox.sqlite3"), "CREATE TABLE IF NOT EXISTS voice_notes (id TEXT PRIMARY KEY, sealed BLOB NOT NULL)").map_err(noted("voice", NOTES_UNREADABLE))
}
fn read_note(store: &SecretStore, id: Uuid, sealed: &[u8]) -> Result<VoiceNote> {
    let bytes = store.unprotect(sealed, format!("regents-cloak/voice/v1/{id}").as_bytes()).map_err(|_| "Cloak could not unlock this voice note.")?;
    serde_json::from_slice(&bytes).map_err(|_| "The saved voice note is unreadable.".into())
}
fn read_saved(db: &Connection, root: &Path, id: Uuid) -> Result<VoiceNote> {
    let sealed: Vec<u8> = db.query_row("SELECT sealed FROM voice_notes WHERE id=?1", [id.to_string()], |r| r.get(0)).map_err(|_| "This voice note is unavailable.")?;
    read_note(&SecretStore::new(root), id, &sealed)
}
fn seal_note(root: &Path, note: &VoiceNote) -> Result<Vec<u8>> {
    let plain = serde_json::to_vec(note).map_err(noted("voice", UNSAVED))?;
    SecretStore::new(root).protect(&plain, format!("regents-cloak/voice/v1/{}", note.id).as_bytes()).map_err(|_| "Cloak could not protect this voice note.".into())
}
fn with_tx<T>(root: &Path, err_msg: &'static str, f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T>) -> Result<T> {
    let mut db = database(root)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(noted("voice", err_msg))?;
    let out = f(&tx)?;
    tx.commit().map_err(noted("voice", err_msg))?;
    Ok(out)
}

#[tauri::command]
pub fn list_voice_notes(runtime: State<'_, Arc<CloakRuntime>>) -> Result<Vec<VoiceNote>> {
    let (store, db) = (SecretStore::new(&runtime.data_dir), database(&runtime.data_dir)?);
    let err = |e: rusqlite::Error| noted("voice", NOTES_UNREADABLE)(e);
    let mut q = db.prepare("SELECT id, sealed FROM voice_notes ORDER BY rowid DESC").map_err(err)?;
    let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))).map_err(err)?;
    rows.map(|row| {
        let (id, sealed) = row.map_err(err)?;
        read_note(&store, Uuid::parse_str(&id).map_err(noted("voice", NOTES_UNREADABLE))?, &sealed)
    }).collect()
}

#[tauri::command]
pub fn save_voice_transcript(runtime: State<'_, Arc<CloakRuntime>>, id: Uuid, title: String, duration_seconds: f64, source: Source, transcript: String) -> Result<VoiceNote> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 256 { return Err("Give the voice note a title under 256 characters.".into()); }
    if !duration_seconds.is_finite() || duration_seconds < 0.0 { return Err("The recording length is unreadable.".into()); }
    if transcript.trim().is_empty() || transcript.len() > 128_000 { return Err("The transcript is empty or over 128 KB.".into()); }
    let root = &runtime.data_dir;
    let note = VoiceNote { id, title: title.to_owned(), created: chrono::Utc::now().to_rfc3339(), duration_seconds, source, transcript, local_summary: None, action_items: Vec::new(), model_used: None };
    with_tx(root, UNSAVED, |tx| {
        if let Some(bytes) = tx.query_row("SELECT sealed FROM voice_notes WHERE id=?1", [id.to_string()], |r| r.get::<_, Vec<u8>>(0)).optional().map_err(noted("voice", UNSAVED))? {
            let saved = read_note(&SecretStore::new(root), id, &bytes)?;
            return if saved.transcript == note.transcript { Ok(saved) } else { Err("A different transcript was already saved for this recording.".into()) };
        }
        tx.execute("INSERT INTO voice_notes (id,sealed) VALUES (?1,?2)", params![id.to_string(), seal_note(root, &note)?]).map_err(noted("voice", UNSAVED))?;
        Ok(note)
    })
}

#[tauri::command]
pub async fn summarize_voice_note(runtime: State<'_, Arc<CloakRuntime>>, id: Uuid) -> Result<VoiceNote> { summarize(&runtime, id).await }

async fn summarize(runtime: &CloakRuntime, id: Uuid) -> Result<VoiceNote> {
    let root = &runtime.data_dir;
    let note = read_saved(&database(root)?, root, id)?;
    let mut cfg = runtime.door_state.config();
    if !cfg.local_server_url.as_deref().map_or_else(|| runtime.managed_llama.base_url().is_some(), is_loopback_url) { return Err(NO_LOCAL_MODEL.into()); }
    cfg.response_effort = ResponseEffort::Low;
    let answer = dispatch_local_loopback(runtime, &cfg, &cfg.default_model, &[json!({ "role": "user", "content": summary_prompt(&note.transcript, &note.title) })], 0, |_| {}).await;
    if answer.failure.is_some() { return Err(answer.reply); }
    let (summary, action_items) = parse_summary(&answer.reply);
    with_tx(root, SUMMARY_UNSAVED, |tx| {
        let mut note = read_saved(tx, root, id)?;
        (note.local_summary, note.action_items, note.model_used) = (Some(summary), action_items, Some(answer.model));
        tx.execute("UPDATE voice_notes SET sealed=?2 WHERE id=?1", params![id.to_string(), seal_note(root, &note)?]).map_err(noted("voice", SUMMARY_UNSAVED))?;
        Ok(note)
    })
}

fn summary_prompt(transcript: &str, title: &str) -> String {
    format!("Summarize the following offline voice note / meeting transcript (\"{title}\") strictly from the text provided.\n\
        Respond in exactly this format:\n\nSummary:\n<2-4 concise sentences capturing key decisions and points>\n\n\
        Action Items:\n- <action item 1>\n- <action item 2>\n(If there are no action items, write \"- None\".)\n\nTranscript:\n{}",
        transcript.trim().chars().take(32_000).collect::<String>())
}

fn parse_summary(response: &str) -> (String, Vec<String>) {
    let trimmed = response.trim();
    if trimmed.is_empty() { return (String::new(), Vec::new()); }
    let clean_bullet = |l: &str| ["- [ ] ", "- [x] ", "- ", "* ", "• "].iter().find_map(|p| l.trim().strip_prefix(p)).unwrap_or(l.trim()).trim().to_owned();
    let (mut summary, mut items, mut in_actions) = (Vec::new(), Vec::new(), false);
    for line in trimmed.lines().map(str::trim) {
        let (lower, trailing) = (line.to_lowercase(), line.split_once(':').map_or("", |(_, r)| r.trim()));
        if lower.starts_with("action items:") || matches!(lower.as_str(), "## action items" | "**action items:**" | "**action items**") {
            in_actions = true;
            if !trailing.is_empty() && !trailing.eq_ignore_ascii_case("none") && trailing != "-" { items.push(clean_bullet(trailing)); }
        } else if lower.starts_with("summary:") || matches!(lower.as_str(), "## summary" | "**summary:**" | "**summary**") {
            in_actions = false; if !trailing.is_empty() { summary.push(trailing); }
        } else if in_actions {
            let item = clean_bullet(line); if !item.is_empty() && !matches!(item.to_lowercase().as_str(), "none" | "none.") { items.push(item); }
        } else if !line.is_empty() { summary.push(line); }
    }
    let joined = summary.join(" ");
    (if joined.trim().is_empty() { trimmed } else { joined.trim() }.to_owned(), items)
}

#[tauri::command]
pub fn delete_voice_note(runtime: State<'_, Arc<CloakRuntime>>, id: Uuid) -> Result<()> {
    database(&runtime.data_dir)?.execute("DELETE FROM voice_notes WHERE id=?1", [id.to_string()]).map(drop).map_err(noted("voice", "Cloak couldn't delete this voice note. Try again."))
}

#[tauri::command]
pub async fn transcribe_voice_wav(request: tauri::ipc::Request<'_>) -> Result<String> {
    use std::borrow::Cow;
    const LIMIT: usize = 32 * 1024 * 1024;
    let invalid = || "Choose a PCM WAV recording under 32 MB.".to_string();
    let data: Cow<'_, [u8]> = match request.body() {
        tauri::ipc::InvokeBody::Raw(b) if b.len() <= LIMIT => Cow::Borrowed(b),
        tauri::ipc::InvokeBody::Json(serde_json::Value::Array(items)) if items.len() <= LIMIT =>
            Cow::Owned(items.iter().map(|i| i.as_u64().and_then(|n| u8::try_from(n).ok()).ok_or_else(invalid)).collect::<Result<Vec<u8>>>()?),
        _ => return Err(invalid()),
    };
    if !data.starts_with(b"RIFF") || data.get(8..12) != Some(b"WAVE") { return Err(invalid()); }
    #[cfg(windows)] {
        use std::process::Stdio;
        use tokio::io::AsyncWriteExt;
        let mut cmd = tokio::process::Command::new(crate::platform_io::system_powershell()?);
        crate::platform_io::configure_hidden_tokio(&mut cmd);
        let mut child = cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", include_str!("voice-transcribe.ps1")])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn().map_err(|_| "Windows Speech could not start.")?;
        let mut input = child.stdin.take().ok_or("Windows Speech did not accept audio.")?;
        let run = async {
            input.write_all(&data).await.map_err(|_| "Windows Speech did not accept this recording.")?; drop(input);
            let out = child.wait_with_output().await.map_err(|_| "Windows Speech stopped.")?;
            if !out.status.success() { return Err("Offline recognition could not process this WAV. Install English speech recognition in Windows language settings.".into()); }
            let s = String::from_utf8(out.stdout).map_err(|_| "Windows Speech returned unreadable text.")?;
            let t = s.trim().trim_start_matches('\u{feff}').trim();
            if t.is_empty() { return Err("Windows Speech found no words in this recording.".into()); }
            Ok(t.to_owned())
        };
        tokio::time::timeout(std::time::Duration::from_secs(240), run).await.map_err(|_| "Offline transcription timed out. Try a shorter recording.")?
    }
    #[cfg(not(windows))] Err("Offline voice transcription is currently available on Windows only.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TempDirGuard;
    use cloak_core::DoorRoute;
    use std::time::Duration;
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}, time::timeout};

    const LOCAL_ANSWER: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"Summary:\\nThe west office review is done.\\n\\nAction Items:\\n- Send the Thursday agenda\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    async fn read_body(stream: &mut TcpStream) -> Vec<u8> {
        let (mut buf, mut chunk) = (Vec::new(), [0u8; 4096]);
        loop {
            let n = stream.read(&mut chunk).await.expect("read request"); assert!(n > 0); buf.extend_from_slice(&chunk[..n]);
            let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else { continue; };
            let len: usize = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase().lines().find_map(|l| l.strip_prefix("content-length:")).unwrap().trim().parse().unwrap();
            while buf.len() < end + 4 + len { let n = stream.read(&mut chunk).await.unwrap(); assert!(n > 0); buf.extend_from_slice(&chunk[..n]); }
            return buf[end + 4..end + 4 + len].to_vec();
        }
    }
    #[tokio::test]
    async fn a_voice_note_is_summarized_by_the_local_model_alone() {
        let tmp = TempDirGuard::new("voice-summary");
        let rt = CloakRuntime::open_in_dir(tmp.path().join("data"), tmp.path().join("home"));
        let (root, id, title, transcript) = (&rt.data_dir, Uuid::new_v4(), "Site visit", "We reviewed the west office. Please send the Thursday agenda.");
        let note = VoiceNote { id, title: title.into(), created: chrono::Utc::now().to_rfc3339(), duration_seconds: 42.0, source: Source::LiveMic, transcript: transcript.into(), local_summary: None, action_items: Vec::new(), model_used: None };
        database(root).unwrap().execute("INSERT INTO voice_notes (id,sealed) VALUES (?1,?2)", params![id.to_string(), seal_note(root, &note).unwrap()]).unwrap();
        rt.credentials.lock().unwrap().set_near_api_key(Some("near-secret-test-key-0001".into())).unwrap();
        let elsewhere = TcpListener::bind("127.0.0.1:0").await.unwrap();
        rt.door_state.update_config(|c| { c.default_route = DoorRoute::Near; c.local_server_url = Some(format!("https://127.0.0.1:{}", elsewhere.local_addr().unwrap().port())); });
        assert!(summarize(&rt, id).await.is_err() && timeout(Duration::from_millis(200), elsewhere.accept()).await.is_err());
        let kept = read_saved(&database(root).unwrap(), root, id).unwrap();
        assert!(kept.local_summary.is_none() && kept.model_used.is_none());
        let local = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = local.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let mut bodies = Vec::new();
            while let Ok(Ok((mut s, _))) = timeout(Duration::from_millis(500), local.accept()).await { bodies.push(read_body(&mut s).await); s.write_all(LOCAL_ANSWER.as_bytes()).await.unwrap(); }
            bodies
        });
        rt.door_state.update_config(|c| c.local_server_url = Some(format!("http://127.0.0.1:{port}")));
        let summarized = summarize(&rt, id).await.expect("summarized locally");
        let bodies = server.await.unwrap();
        assert!(bodies.len() == 1 && serde_json::from_slice::<serde_json::Value>(&bodies[0]).unwrap()["messages"] == json!([{ "role": "user", "content": summary_prompt(transcript, title) }]));
        let saved = read_saved(&database(root).unwrap(), root, id).unwrap();
        for n in [&summarized, &saved] { assert_eq!((n.local_summary.as_deref(), n.action_items.as_slice(), &n.model_used), (Some("The west office review is done."), &["Send the Thursday agenda".to_string()][..], &Some(rt.door_state.config().default_model))); }
    }
}
