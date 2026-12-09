use std::{path::{Path, PathBuf}, sync::{Arc, Mutex, MutexGuard}};
use cloak_core::{LocalFolderRagIndex, RagHit, library_archive::{Collection, save_archive}, rag::{LibraryDocument, verify_passage}};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;
use super::{CloakRuntime, LocalLoopbackClient, RagFolderDto, workspace_agent};

const LLAMA_SERVER_REL: &str = if cfg!(windows) { "llama-runtime/llama-server.exe" } else { "llama-runtime/llama-server" };
const WORKSPACE_AGENT_REL: &str = if cfg!(windows) { "workspace-agent/cloak-workspace-agent.exe" } else { "workspace-agent/cloak-workspace-agent" };
const DEFAULT_RENEWAL: &[&str] = &["renew", "notice of nonrenewal", "roll over", "rolls over", "extends automatically", "automatically extends", "successive terms", "notice of cancellation"];

async fn work<T: Send + 'static>(task: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(task).await.map_err(|_| "Library work was interrupted.".to_string())?
}
fn lock_rag(index: &Mutex<LocalFolderRagIndex>) -> Result<MutexGuard<'_, LocalFolderRagIndex>, String> { index.lock().map_err(|_| "The Library is unavailable.".into()) }
fn err_str<T, E: ToString>(r: Result<T, E>) -> Result<T, String> { r.map_err(|e| e.to_string()) }

#[derive(Serialize)] #[serde(rename_all = "camelCase")]
pub struct RenewalSource { document: LibraryDocument, had_text: bool }
#[derive(Serialize)] #[serde(tag = "method", content = "passages", rename_all = "camelCase")]
pub enum LibraryAnswer { TextSearch(Vec<RagHit>), ModelSelection(Vec<RagHit>) }

#[tauri::command]
pub async fn library_search(runtime: State<'_, Arc<CloakRuntime>>, folder_id: String, question: String) -> Result<Vec<RagHit>, String> {
    let (index, query_embedding) = (runtime.rag_index.clone(), runtime.embed_query_if_ready(&question).await);
    work(move || {
        let mut db = lock_rag(&index)?;
        err_str(db.reindex_folder(&folder_id))?;
        err_str(db.hybrid_search(Some(&folder_id), &question, query_embedding.as_deref(), 12))
    }).await
}

#[tauri::command]
pub async fn library_renewal(runtime: State<'_, Arc<CloakRuntime>>, folder_id: String, recipe_name: Option<String>) -> Result<Vec<RenewalSource>, String> {
    let (index, dir) = (runtime.rag_index.clone(), runtime.data_dir.clone());
    work(move || {
        let mut db = lock_rag(&index)?;
        err_str(db.reindex_folder(&folder_id))?;
        let docs = err_str(db.library_documents(&folder_id))?;
        let phrases: Vec<String> = match recipe_name {
            Some(name) => super::recipes::phrases(&dir, &name)?.into_iter().map(|p| p.to_lowercase()).collect(),
            None => DEFAULT_RENEWAL.iter().map(|s| (*s).to_owned()).collect(),
        };
        Ok(docs.into_iter().map(|mut document| {
            let had_text = !document.passages.is_empty();
            document.passages.retain(|p| { let t = p.text.to_lowercase(); phrases.iter().any(|ph| t.contains(ph)) });
            RenewalSource { document, had_text }
        }).collect())
    }).await
}

#[tauri::command]
pub async fn library_open_passage(runtime: State<'_, Arc<CloakRuntime>>, folder_id: String, path: String, citation: String, text: String) -> Result<String, String> {
    let index = runtime.rag_index.clone();
    work(move || {
        let db = lock_rag(&index)?;
        let root = err_str(db.folder_summary(&folder_id))?.ok_or("Select an approved folder.")?;
        let recorded = err_str(db.library_documents(&folder_id))?.into_iter().any(|d| d.relative_path == path && d.passages.iter().any(|p| p.citation == citation && p.text == text));
        if !recorded || !err_str(verify_passage(Path::new(&root.path), &path, &citation, &text))? { return Err("This source changed. Search the collection again.".into()); }
        Ok(text)
    }).await
}

#[tauri::command]
pub async fn library_export(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>, folder_id: String, password: String) -> Result<bool, String> {
    let index = runtime.rag_index.clone();
    work(move || {
        let Some(path) = app.dialog().file().set_title("Export encrypted collection").set_file_name("Collection.cloaklibrary").add_filter("Cloak Library", &["cloaklibrary"]).blocking_save_file() else { return Ok(false); };
        let mut db = lock_rag(&index)?;
        save_archive(&err_str(path.into_path())?, &Collection::from_folder(&mut db, &folder_id)?.seal(&password)?)?;
        Ok(true)
    }).await
}

#[tauri::command]
pub async fn library_restore(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>, password: String) -> Result<Option<RagFolderDto>, String> {
    let rt = runtime.inner().clone();
    work(move || {
        let Some(path) = app.dialog().file().set_title("Open encrypted collection").add_filter("Cloak Library", &["cloaklibrary"]).blocking_pick_file() else { return Ok(None); };
        let collection = Collection::open(&err_str(path.into_path())?, &password)?;
        let Some(parent) = app.dialog().file().set_title("Choose restore destination").blocking_pick_folder() else { return Ok(None); };
        let result = collection.restore(&err_str(parent.into_path())?)?;
        let folder = rt.add_rag_folder_internal(result.to_str().ok_or("Restored source path is unavailable.")?)
            .map_err(|e| format!("Files restored to {}. Add the folder to Library to index it. {e}", result.display()))?;
        Ok(Some(folder))
    }).await
}

fn check_sources(runtime: &CloakRuntime, folder: &str, root: &Path, hits: &[RagHit]) -> Result<(), String> {
    let db = lock_rag(&runtime.rag_index)?;
    let summary = err_str(db.folder_summary(folder))?.ok_or("Folder access was removed.")?;
    if Path::new(&summary.path) != root { return Err("The selected folder changed.".into()); }
    for hit in hits {
        if !err_str(verify_passage(root, &hit.relative_path, &hit.citation, &hit.snippet))? { return Err("The source changed. Search the collection again.".into()); }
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
    let resources = err_str(app.path().resource_dir())?;
    let installed = resources.join(LLAMA_SERVER_REL).canonicalize().map_err(|_| "The bundled model engine is missing.")?;
    let running_bin = worker.binary_path.as_deref().and_then(|p| Path::new(p).canonicalize().ok());
    let allowed_wrapper = crate::linux_llama_bwrap_wrapper_path().and_then(|p| p.canonicalize().ok());
    if running_bin.as_ref() != Some(&installed) && (allowed_wrapper.is_none() || running_bin != allowed_wrapper) {
        return Err("This action requires Cloak’s bundled model engine.".into());
    }
    let (index, id, q) = (runtime.rag_index.clone(), folder_id.clone(), question.to_owned());
    let (root, hits) = work(move || {
        let mut db = lock_rag(&index)?;
        err_str(db.reindex_folder(&id))?;
        let root = err_str(db.folder_summary(&id))?.ok_or("Select an approved folder.")?.path;
        Ok((PathBuf::from(root), err_str(db.scoped_search(Some(&id), &q, 12))?))
    }).await?;
    if *revoked.borrow() { return Err("The model or privacy settings changed. Ask again.".into()); }
    if worker.model_id.as_deref() == Some("smollm2-360m-instruct") { check_sources(&runtime, &folder_id, &root, &hits)?; return Ok(LibraryAnswer::TextSearch(hits)); }
    if hits.is_empty() { return Ok(LibraryAnswer::ModelSelection(Vec::new())); }
    let valid = || {
        if runtime.managed_llama.status() != worker || runtime.door_state.config() != policy { return Err("The model or privacy settings changed. Ask again.".into()); }
        check_sources(&runtime, &folder_id, &root, &hits)
    };
    let client = err_str(LocalLoopbackClient::new(endpoint))?;
    let ids = workspace_agent::select(
        &resources.join(WORKSPACE_AGENT_REL), question, model, hits.len(), revoked, valid,
        || { valid()?; Ok(hits.iter().map(|h| h.snippet.clone()).collect()) },
        |body: Value| { let client = &client; async move { err_str(serde_json::from_slice(&err_str(client.chat_completions(&err_str(serde_json::to_vec(&body))?).await)?)) } },
    ).await?;
    valid()?;
    ids.iter().map(|id| id.checked_sub(1).and_then(|i| hits.get(i)).cloned().ok_or_else(|| "The agent selected an unknown passage.".into()))
        .collect::<Result<_, _>>().map(LibraryAnswer::ModelSelection)
}
