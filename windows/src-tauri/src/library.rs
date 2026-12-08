use super::{CloakRuntime, LocalLoopbackClient, RagFolderDto, workspace_agent};
use cloak_core::{RagHit, library_archive::{Collection, save_archive}, rag::{LibraryDocument, verify_passage}};
use serde::Serialize;
use serde_json::Value;
use std::{path::{Path, PathBuf}, sync::Arc};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

#[cfg(windows)] const LLAMA_SERVER_REL: &str = "llama-runtime/llama-server.exe";
#[cfg(not(windows))] const LLAMA_SERVER_REL: &str = "llama-runtime/llama-server";
#[cfg(windows)] const WORKSPACE_AGENT_REL: &str = "workspace-agent/cloak-workspace-agent.exe";
#[cfg(not(windows))] const WORKSPACE_AGENT_REL: &str = "workspace-agent/cloak-workspace-agent";

async fn work<T: Send + 'static>(task: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(task).await.map_err(|_| "Library work was interrupted.".to_string())?
}

#[derive(Serialize)] #[serde(rename_all = "camelCase")]
pub struct RenewalSource { document: LibraryDocument, had_text: bool }

#[derive(Serialize)]
#[serde(tag = "method", content = "passages", rename_all = "camelCase")]
pub enum LibraryAnswer { TextSearch(Vec<RagHit>), ModelSelection(Vec<RagHit>) }

#[tauri::command]
pub async fn library_search(runtime: State<'_, Arc<CloakRuntime>>, folder_id: String, question: String) -> Result<Vec<RagHit>, String> {
    let index = runtime.rag_index.clone();
    let query_embedding = runtime.embed_query_if_ready(&question).await;
    work(move || {
        let mut db = index.lock().map_err(|_| "The Library is unavailable.")?;
        db.reindex_folder(&folder_id).map_err(|e| e.to_string())?;
        db.hybrid_search(Some(&folder_id), &question, query_embedding.as_deref(), 12).map_err(|e| e.to_string())
    }).await
}

#[tauri::command]
pub async fn library_renewal(runtime: State<'_, Arc<CloakRuntime>>, folder_id: String, recipe_name: Option<String>) -> Result<Vec<RenewalSource>, String> {
    let (index, dir) = (runtime.rag_index.clone(), runtime.data_dir.clone());
    work(move || {
        let mut db = index.lock().map_err(|_| "The Library is unavailable.")?;
        db.reindex_folder(&folder_id).map_err(|e| e.to_string())?;
        let docs = db.library_documents(&folder_id).map_err(|e| e.to_string())?;
        let raw: Vec<String> = match recipe_name {
            Some(name) => super::recipes::phrases(&dir, &name)?,
            None => ["renew", "notice of nonrenewal", "roll over", "rolls over", "extends automatically", "automatically extends", "successive terms", "notice of cancellation"]
                .into_iter().map(str::to_owned).collect(),
        };
        let phrases: Vec<_> = raw.iter().map(|p| p.to_lowercase()).collect();
        Ok(docs.into_iter().map(|mut document| {
            let had_text = !document.passages.is_empty();
            document.passages.retain(|p| { let text = p.text.to_lowercase(); phrases.iter().any(|ph| text.contains(ph)) });
            RenewalSource { document, had_text }
        }).collect())
    }).await
}

#[tauri::command]
pub async fn library_open_passage(runtime: State<'_, Arc<CloakRuntime>>, folder_id: String, path: String, citation: String, text: String) -> Result<String, String> {
    let index = runtime.rag_index.clone();
    work(move || {
        let db = index.lock().map_err(|_| "The Library is unavailable.")?;
        let root = db.folder_summary(&folder_id).map_err(|e| e.to_string())?.ok_or("Select an approved folder.")?;
        let recorded = db.library_documents(&folder_id).map_err(|e| e.to_string())?.into_iter()
            .any(|doc| doc.relative_path == path && doc.passages.iter().any(|p| p.citation == citation && p.text == text));
        if !recorded || !verify_passage(Path::new(&root.path), &path, &citation, &text).map_err(|e| e.to_string())? {
            return Err("This source changed. Search the collection again.".into());
        }
        Ok(text)
    }).await
}

#[tauri::command]
pub async fn library_export(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>, folder_id: String, password: String) -> Result<bool, String> {
    let index = runtime.rag_index.clone();
    work(move || {
        let Some(path) = app.dialog().file().set_title("Export encrypted collection").set_file_name("Collection.cloaklibrary")
            .add_filter("Cloak Library", &["cloaklibrary"]).blocking_save_file() else { return Ok(false); };
        let path = path.into_path().map_err(|e| e.to_string())?;
        let mut db = index.lock().map_err(|_| "The Library is unavailable.")?;
        save_archive(&path, &Collection::from_folder(&mut db, &folder_id)?.seal(&password)?)?;
        Ok(true)
    }).await
}

#[tauri::command]
pub async fn library_restore(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>, password: String) -> Result<Option<RagFolderDto>, String> {
    let rt = runtime.inner().clone();
    work(move || {
        let Some(path) = app.dialog().file().set_title("Open encrypted collection").add_filter("Cloak Library", &["cloaklibrary"]).blocking_pick_file()
        else { return Ok(None); };
        let collection = Collection::open(&path.into_path().map_err(|e| e.to_string())?, &password)?;
        let Some(parent) = app.dialog().file().set_title("Choose restore destination").blocking_pick_folder() else { return Ok(None); };
        let result = collection.restore(&parent.into_path().map_err(|e| e.to_string())?)?;
        let folder = rt.add_rag_folder_internal(result.to_str().ok_or("Restored source path is unavailable.")?)
            .map_err(|e| format!("Files restored to {}. Add the folder to Library to index it. {e}", result.display()))?;
        Ok(Some(folder))
    }).await
}

fn check_sources(runtime: &CloakRuntime, folder: &str, root: &Path, hits: &[RagHit]) -> Result<(), String> {
    let db = runtime.rag_index.lock().map_err(|_| "Library unavailable.")?;
    let summary = db.folder_summary(folder).map_err(|e| e.to_string())?.ok_or("Folder access was removed.")?;
    if Path::new(&summary.path) != root { return Err("The selected folder changed.".into()); }
    for hit in hits {
        if !verify_passage(root, &hit.relative_path, &hit.citation, &hit.snippet).map_err(|e| e.to_string())? {
            return Err("The source changed. Search the collection again.".into());
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn library_ask_local(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>, folder_id: String, question: String) -> Result<LibraryAnswer, String> {
    let question = question.trim();
    if question.is_empty() || question.chars().count() > 2000 { return Err("Enter a question of up to 2,000 characters.".into()); }
    let (revoked, policy, worker) = (runtime.workspace_runs.subscribe()?, runtime.door_state.config(), runtime.managed_llama.status());
    if policy.door_paused { return Err("Resume Cloak to use the local agent.".into()); }
    let endpoint = worker.base_url.as_deref().filter(|_| worker.running).ok_or("Start an installed model in Local Models first.")?;
    let model = worker.model_name.as_deref().ok_or("Choose a local model first.")?;
    if policy.local_server_url.is_some() { return Err("Select the bundled model in Local Models first.".into()); }
    let resources = app.path().resource_dir().map_err(|e| e.to_string())?;
    let installed = resources.join(LLAMA_SERVER_REL).canonicalize().map_err(|_| "The bundled model engine is missing.")?;
    let running_bin = worker.binary_path.as_deref().and_then(|p| Path::new(p).canonicalize().ok());
    let allowed_wrapper = crate::linux_llama_bwrap_wrapper_path().and_then(|p| p.canonicalize().ok());
    if running_bin.as_ref() != Some(&installed) && (allowed_wrapper.is_none() || running_bin != allowed_wrapper) {
        return Err("This action requires Cloak’s bundled model engine.".into());
    }
    let (index, id, q) = (runtime.rag_index.clone(), folder_id.clone(), question.to_owned());
    let (root, hits) = work(move || {
        let mut db = index.lock().map_err(|_| "Library unavailable.")?;
        db.reindex_folder(&id).map_err(|e| e.to_string())?;
        let root = db.folder_summary(&id).map_err(|e| e.to_string())?.ok_or("Select an approved folder.")?.path;
        let hits = db.scoped_search(Some(&id), &q, 12).map_err(|e| e.to_string())?;
        Ok((PathBuf::from(root), hits))
    }).await?;
    if *revoked.borrow() { return Err("The model or privacy settings changed. Ask again.".into()); }
    if worker.model_id.as_deref() == Some("smollm2-360m-instruct") {
        check_sources(&runtime, &folder_id, &root, &hits)?;
        return Ok(LibraryAnswer::TextSearch(hits));
    }
    if hits.is_empty() { return Ok(LibraryAnswer::ModelSelection(Vec::new())); }
    let valid = || {
        if runtime.managed_llama.status() != worker || runtime.door_state.config() != policy {
            return Err("The model or privacy settings changed. Ask again.".to_string());
        }
        check_sources(&runtime, &folder_id, &root, &hits)
    };
    let client = LocalLoopbackClient::new(endpoint).map_err(|e| e.to_string())?;
    let ids = workspace_agent::select(
        &resources.join(WORKSPACE_AGENT_REL), question, model, hits.len(), revoked, valid,
        || { valid()?; Ok(hits.iter().map(|h| h.snippet.clone()).collect()) },
        |body: Value| {
            let client = &client;
            async move {
                let bytes = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
                serde_json::from_slice(&client.chat_completions(&bytes).await.map_err(|e| e.to_string())?).map_err(|e| e.to_string())
            }
        },
    ).await?;
    valid()?;
    ids.iter().map(|id| id.checked_sub(1).and_then(|i| hits.get(i)).cloned().ok_or_else(|| "The agent selected an unknown passage.".into()))
        .collect::<Result<_, _>>().map(LibraryAnswer::ModelSelection)
}
