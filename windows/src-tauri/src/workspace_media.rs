use super::{CloakRuntime, noted};
use cloak_core::rag::media::{MediaCollection, digest, file_digest};
use serde::{Deserialize, Serialize};
#[cfg(windows)]
use std::collections::BTreeMap;
use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
    sync::Arc,
};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

type Result<T> = std::result::Result<T, String>;
const PIN: &str = include_str!("../../../media-worker/pack-windows.sha256");
const BAD_PACK: &str =
    "The media pack is incomplete or has changed. Select the verified Windows pack.";
const NO_PACK: &str = "Cloak couldn't open that folder. Choose the Windows offline media pack.";
const UNCOPIED: &str =
    "Cloak couldn't copy the media pack to this PC. Check there's free space, then try again.";
const UNREAD: &str = "Cloak couldn't read the files in that folder. Try again.";
const INTERRUPTED: &str = "Cloak was interrupted. Try again.";
#[cfg(windows)]
const UNSTAGED: &str =
    "Cloak couldn't prepare the media search. Check there's free space, then try again.";

fn verify_pack(pack: &Path) -> Result<()> {
    let bad = || BAD_PACK.to_string();
    let contents = fs::read(pack.join("files.sha256"))
        .map_err(|_| "Select the Windows offline media pack to use this feature.")?;
    if digest(&contents) != PIN.trim() {
        return Err(bad());
    }
    let manifest = std::str::from_utf8(&contents).map_err(|_| bad())?;
    let mut expected = BTreeSet::from(["files.sha256".to_owned()]);
    for line in manifest.lines() {
        let (hash, name) = line.split_once("  ").ok_or_else(bad)?;
        if !Path::new(name)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
            || !expected.insert(name.to_owned())
        {
            return Err(bad());
        }
        if file_digest(&pack.join(name)).map_err(|_| bad())? != hash {
            return Err(bad());
        }
    }
    let mut found = BTreeSet::new();
    let mut dirs = vec![pack.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).map_err(|_| bad())? {
            let p = entry.map_err(|_| bad())?.path();
            let m = fs::symlink_metadata(&p).map_err(|_| bad())?;
            #[cfg(windows)]
            if std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 != 0 {
                return Err(bad());
            }
            if m.is_dir() {
                dirs.push(p);
                continue;
            }
            if !m.is_file() {
                return Err(bad());
            }
            found.insert(
                p.strip_prefix(pack)
                    .map_err(|_| bad())?
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
    if found != expected {
        return Err(bad());
    }
    Ok(())
}

#[tauri::command]
pub async fn choose_windows_media_pack(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<bool> {
    let root = runtime.data_dir.clone();
    tokio::task::spawn_blocking(move || {
        let Some(f) = app
            .dialog()
            .file()
            .set_title("Choose the Windows offline media pack")
            .blocking_pick_folder()
        else {
            return Ok(false);
        };
        let path = f
            .into_path()
            .map_err(noted("media", NO_PACK))?
            .canonicalize()
            .map_err(noted("media", NO_PACK))?;
        verify_pack(&path)?;
        let installed = root.join("qvac-media-v1");
        if installed.exists() {
            verify_pack(&installed)?;
            return Ok(true);
        }
        let temporary = tempfile::Builder::new()
            .prefix("media-setup-")
            .tempdir_in(&root)
            .map_err(noted("media", UNCOPIED))?;
        let manifest =
            fs::read_to_string(path.join("files.sha256")).map_err(noted("media", UNCOPIED))?;
        if digest(manifest.as_bytes()) != PIN.trim() {
            return Err("The selected pack changed during import.".into());
        }
        for line in manifest.lines() {
            let (_, filename) = line.split_once("  ").ok_or(BAD_PACK)?;
            let to = temporary.path().join(filename);
            fs::create_dir_all(to.parent().ok_or(BAD_PACK)?).map_err(noted("media", UNCOPIED))?;
            fs::copy(path.join(filename), to).map_err(noted("media", UNCOPIED))?;
        }
        fs::write(temporary.path().join("files.sha256"), manifest)
            .map_err(noted("media", UNCOPIED))?;
        verify_pack(temporary.path())?;
        // The regular user owns this staged copy. The worker receives read/execute here only.
        if let Err(err) = fs::rename(temporary.path(), &installed) {
            if installed.is_dir() {
                verify_pack(&installed)?;
            } else {
                super::session_log::note("media", format!("{err:?}"));
                return Err(UNCOPIED.into());
            }
        }
        Ok(true)
    })
    .await
    .map_err(noted("media", INTERRUPTED))?
}

fn collection(runtime: &CloakRuntime, id: &str) -> Result<PathBuf> {
    let db = runtime
        .rag_index
        .lock()
        .map_err(|_| "Library is unavailable.")?;
    Ok(PathBuf::from(
        db.folder_summary(id)
            .map_err(|e| e.to_string())?
            .ok_or("Select an approved Library folder.")?
            .path,
    ))
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Match {
    path: String,
    digest: String,
    score: f64,
}
#[derive(Serialize)]
pub struct Search {
    matches: Vec<Match>,
    skipped: usize,
}
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Deserialize)]
struct Rank {
    id: String,
    score: f64,
}
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum WorkerOutput {
    Object { ranked: Vec<Rank> },
    List(Vec<Rank>),
}
impl WorkerOutput {
    #[cfg_attr(not(windows), allow(dead_code))]
    fn into_ranked(self) -> Vec<Rank> {
        match self {
            Self::Object { ranked } => ranked,
            Self::List(ranked) => ranked,
        }
    }
}
#[cfg(windows)]
struct Staged {
    path: String,
    digest: String,
}

#[tauri::command]
pub async fn search_windows_media(
    runtime: State<'_, Arc<CloakRuntime>>,
    folder_id: String,
    query: String,
) -> Result<Search> {
    if query.trim().is_empty() || query.len() > 2048 {
        return Err("Enter a search phrase under 2 KB.".into());
    }
    #[cfg(not(windows))]
    {
        let _ = (runtime, folder_id);
        Err("Media search needs Windows.".into())
    }
    #[cfg(windows)]
    {
        use std::process::Stdio;
        let root = collection(&runtime, &folder_id)?;
        let pack = runtime.data_dir.join("qvac-media-v1");
        let mut revoked = runtime.workspace_runs.subscribe()?;
        let valid = revoked.clone();
        let source_root = root.clone();
        let source_pack = pack.clone();
        let (scratch, sources, skipped) = tokio::task::spawn_blocking(move || -> Result<_> {
            verify_pack(&source_pack)?;
            let scratch = tempfile::Builder::new()
                .prefix("cloak-media-")
                .tempdir()
                .map_err(noted("media", UNSTAGED))?;
            let directory = MediaCollection::open(&source_root).map_err(noted("media", UNREAD))?;
            let (paths, mut skipped) = directory.paths().map_err(noted("media", UNREAD))?;
            let mut sources = BTreeMap::new();
            for path in paths {
                if *valid.borrow() {
                    return Err("The selected collection changed.".into());
                }
                let Ok(bytes) = directory.source(&path) else {
                    skipped += 1;
                    continue;
                };
                let id = sources.len().to_string();
                fs::write(scratch.path().join(&id), &bytes).map_err(noted("media", UNSTAGED))?;
                sources.insert(
                    id,
                    Staged {
                        path,
                        digest: digest(&bytes),
                    },
                );
            }
            if sources.is_empty() {
                return Err(
                    "No readable PNG screenshots or PCM WAV clips up to 10 seconds were found."
                        .into(),
                );
            }
            let bytes = serde_json::to_vec(&serde_json::json!({
                "query": query,
                "ids": sources.keys().collect::<Vec<_>>(),
                "cached": {},
                "retain": [],
            }))
            .map_err(noted("media", UNSTAGED))?;
            fs::write(scratch.path().join("request.json"), bytes)
                .map_err(noted("media", UNSTAGED))?;
            Ok((scratch, sources, skipped))
        })
        .await
        .map_err(noted("media", INTERRUPTED))??;
        if *revoked.borrow() || collection(&runtime, &folder_id)? != root {
            return Err("The selected collection changed.".into());
        }
        let ps = super::workspace_voice::system_powershell()?;
        let mut child = tokio::process::Command::new(ps);
        child.env_clear();
        for key in [
            "SystemRoot",
            "WINDIR",
            "TEMP",
            "TMP",
            "LOCALAPPDATA",
            "USERPROFILE",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "COMSPEC",
            "SystemDrive",
        ] {
            if let Some(value) = std::env::var_os(key) {
                child.env(key, value);
            }
        }
        // The worker sees no tokens or provider environment. The selected files appear only as numeric IDs.
        child
            .creation_flags(0x08000000)
            .kill_on_drop(true)
            .env("CLOAK_MEDIA_PACK", pack)
            .env("CLOAK_MEDIA_SCRATCH", scratch.path())
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("media-appcontainer.ps1"),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let status = tokio::select! {
            _=revoked.changed()=>return Err("The selected collection changed.".into()),
            s=child.status()=>s.map_err(|_|"Windows couldn't start media search. Try again.")?,
        };
        if !status.success() {
            let message = match status.code() {
                Some(36) => {
                    "Offline media search stopped on this Windows Server. Open the collection in Cloak on Windows 11, or use Library here to search indexed text."
                }
                _ => {
                    super::session_log::note("media", format!("media search stopped: {status}"));
                    "Windows couldn't finish the media search. Try again."
                }
            };
            return Err(message.into());
        }
        if *revoked.borrow() || collection(&runtime, &folder_id)? != root {
            return Err("The selected collection changed.".into());
        }
        let ranked: Vec<Rank> = serde_json::from_slice::<WorkerOutput>(
            &fs::read(scratch.path().join("result.json"))
                .map_err(|_| "Media search produced no result.")?,
        )
        .map_err(|_| "Unreadable media results.")?
        .into_ranked();
        let mut remaining = sources;
        let mut matches = vec![];
        for item in ranked {
            let source = remaining
                .remove(&item.id)
                .ok_or("Media search returned an unexpected result.")?;
            if !item.score.is_finite() {
                return Err("Unreadable media score.".into());
            }
            matches.push(Match {
                path: source.path,
                digest: source.digest,
                score: item.score,
            });
        }
        if !remaining.is_empty() {
            return Err("The media search was incomplete.".into());
        }
        Ok(Search { matches, skipped })
    }
}

#[tauri::command]
pub async fn open_windows_media(
    runtime: State<'_, Arc<CloakRuntime>>,
    folder_id: String,
    path: String,
    expected: String,
) -> Result<tauri::ipc::Response> {
    let root = collection(&runtime, &folder_id)?;
    let current = root.clone();
    let revoked = runtime.workspace_runs.subscribe()?;
    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let dir = MediaCollection::open(&current).map_err(noted("media", UNREAD))?;
        let bytes = dir
            .source(&path)
            .map_err(|_| "The selected source is unavailable.")?;
        if digest(&bytes) != expected {
            return Err("The source changed. Search again.".into());
        }
        Ok(bytes)
    })
    .await
    .map_err(noted("media", INTERRUPTED))??;
    if *revoked.borrow() || collection(&runtime, &folder_id)? != root {
        return Err("The selected collection changed.".into());
    }
    Ok(tauri::ipc::Response::new(bytes))
}

#[cfg(test)]
mod tests {
    use super::WorkerOutput;

    #[test]
    fn worker_output_parses_object_and_legacy_array() {
        let obj: WorkerOutput = serde_json::from_str(
            r#"{"ranked":[{"id":"0","score":0.91},{"id":"1","score":0.22}],"embedded":{"0":[0.1]}}"#,
        )
        .expect("parse search.cjs object response");
        let ranked = obj.into_ranked();
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].id, "0");

        let legacy: WorkerOutput = serde_json::from_str(r#"[{"id":"2","score":0.5}]"#)
            .expect("parse legacy array response");
        let legacy_ranked = legacy.into_ranked();
        assert_eq!(legacy_ranked.len(), 1);
        assert_eq!(legacy_ranked[0].id, "2");
    }
}
