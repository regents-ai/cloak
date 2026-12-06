use super::CloakRuntime;
use cloak_core::SecretStore;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Arc};
use tauri::State;
use uuid::Uuid;

type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceNote {
    id: Uuid,
    transcript: String,
    created: String,
    summary: String,
    suggestions: Vec<Suggestion>,
}

#[derive(Deserialize, Serialize)]
struct Suggestion {
    quote: String,
    text: String,
    state: Review,
}

#[derive(Deserialize, Serialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Review {
    Pending,
    Saved,
    Dismissed,
}

fn database(root: &Path) -> Result<Connection> {
    let db = Connection::open(root.join("voice-inbox.sqlite3")).map_err(|e| e.to_string())?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS voice_notes (id TEXT PRIMARY KEY, sealed BLOB NOT NULL)",
    )
    .map_err(|e| e.to_string())?;
    Ok(db)
}

fn read_note(root: &Path, id: Uuid, sealed: &[u8]) -> Result<VoiceNote> {
    let bytes = SecretStore::new(root)
        .unprotect(sealed, format!("regents-cloak/voice/v1/{id}").as_bytes())
        .map_err(|_| "Windows could not unlock this voice note.")?;
    serde_json::from_slice(&bytes).map_err(|_| "The saved voice note is unreadable.".into())
}

fn seal_note(root: &Path, note: &VoiceNote) -> Result<Vec<u8>> {
    let plain = serde_json::to_vec(note).map_err(|e| e.to_string())?;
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
        .map_err(|e| e.to_string())?;
    let mut rows = q.query([]).map_err(|e| e.to_string())?;
    let mut notes = Vec::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let id: String = row.get(0).map_err(|e| e.to_string())?;
        let sealed: Vec<u8> = row.get(1).map_err(|e| e.to_string())?;
        notes.push(read_note(
            root,
            Uuid::parse_str(&id).map_err(|e| e.to_string())?,
            &sealed,
        )?);
    }
    Ok(notes)
}

#[tauri::command]
pub fn save_voice_transcript(
    runtime: State<'_, Arc<CloakRuntime>>,
    id: Uuid,
    transcript: String,
) -> Result<VoiceNote> {
    if transcript.trim().is_empty() || transcript.len() > 128_000 {
        return Err("Enter a transcript under 128 KB.".into());
    }
    let sentences: Vec<&str> = transcript
        .split_inclusive(['.', '!', '?', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let summary = sentences
        .iter()
        .take(2)
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    let mut suggestions = Vec::new();
    for sentence in sentences {
        let lowercase = sentence.to_lowercase();
        if [
            "i will ",
            "we will ",
            "i'll ",
            "we'll ",
            "please ",
            "need to ",
            "remember to ",
            "action item",
            "follow up ",
            "todo:",
            "to-do:",
        ]
        .iter()
        .any(|marker| lowercase.contains(marker))
        {
            suggestions.push(Suggestion {
                quote: sentence.to_owned(),
                text: sentence.to_owned(),
                state: Review::Pending,
            });
        }
    }
    let root = &runtime.data_dir;
    let note = VoiceNote {
        id,
        created: chrono::Utc::now().to_rfc3339(),
        transcript,
        summary,
        suggestions,
    };
    let mut db = database(root)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let existing: Option<Vec<u8>> = tx
        .query_row(
            "SELECT sealed FROM voice_notes WHERE id=?1",
            [id.to_string()],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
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
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(note)
}

#[tauri::command]
pub fn review_voice_suggestion(
    runtime: State<'_, Arc<CloakRuntime>>,
    id: Uuid,
    index: usize,
    text: String,
    state: Review,
) -> Result<VoiceNote> {
    if state == Review::Pending
        || (state == Review::Saved && (text.trim().is_empty() || text.len() > 128_000))
    {
        return Err("Enter the task you want to save.".into());
    }
    let root = &runtime.data_dir;
    let mut db = database(root)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let bytes: Vec<u8> = tx
        .query_row(
            "SELECT sealed FROM voice_notes WHERE id=?1",
            [id.to_string()],
            |r| r.get(0),
        )
        .map_err(|_| "This voice note is unavailable.")?;
    let mut note = read_note(root, id, &bytes)?;
    let item = note
        .suggestions
        .get_mut(index)
        .ok_or("This suggestion is unavailable.")?;
    if item.state == Review::Pending {
        item.state = state;
        if state == Review::Saved {
            item.text = text.trim().to_owned();
        }
        tx.execute(
            "UPDATE voice_notes SET sealed=?2 WHERE id=?1",
            params![id.to_string(), seal_note(root, &note)?],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
    }
    Ok(note)
}

#[tauri::command]
pub fn delete_voice_note(runtime: State<'_, Arc<CloakRuntime>>, id: Uuid) -> Result<()> {
    let root = &runtime.data_dir;
    let db = database(root)?;
    db.execute("DELETE FROM voice_notes WHERE id=?1", [id.to_string()])
        .map_err(|e| e.to_string())?;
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
                return Err("Offline recognition could not process this WAV. Install English speech recognition in Windows language settings or paste a transcript.".into());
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
