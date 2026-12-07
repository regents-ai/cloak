use super::{CloakRuntime, LocalLoopbackClient, workspace_agent};
use cloak_core::{RagHit, rag::verify_passage};
use serde::Serialize;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tauri::{AppHandle, Manager, State};

fn check_sources(
    runtime: &CloakRuntime,
    folder: &str,
    root: &Path,
    hits: &[RagHit],
) -> Result<(), String> {
    let db = runtime
        .rag_index
        .lock()
        .map_err(|_| "Library unavailable.")?;
    let summary = db
        .folder_summary(folder)
        .map_err(|e| e.to_string())?
        .ok_or("Folder access was removed.")?;
    if Path::new(&summary.path) != root {
        return Err("The selected folder changed.".into());
    }
    for hit in hits {
        if !verify_passage(root, &hit.relative_path, &hit.citation, &hit.snippet)
            .map_err(|e| e.to_string())?
        {
            return Err("The source changed. Search the collection again.".into());
        }
    }
    Ok(())
}

#[cfg(windows)]
const LLAMA_SERVER_REL: &str = "llama-runtime/llama-server.exe";
#[cfg(not(windows))]
const LLAMA_SERVER_REL: &str = "llama-runtime/llama-server";

#[cfg(windows)]
const WORKSPACE_AGENT_REL: &str = "workspace-agent/cloak-workspace-agent.exe";
#[cfg(not(windows))]
const WORKSPACE_AGENT_REL: &str = "workspace-agent/cloak-workspace-agent";

#[derive(Serialize)]
#[serde(tag = "method", content = "passages", rename_all = "camelCase")]
pub enum LibraryAnswer {
    TextSearch(Vec<RagHit>),
    ModelSelection(Vec<RagHit>),
}

#[tauri::command]
pub async fn library_ask_local(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    folder_id: String,
    question: String,
) -> Result<LibraryAnswer, String> {
    let question = question.trim();
    if question.is_empty() || question.chars().count() > 2000 {
        return Err("Enter a question of up to 2,000 characters.".into());
    }
    let revoked = runtime.workspace_runs.subscribe()?;
    let policy = runtime.door_state.config();
    if policy.door_paused {
        return Err("Resume Cloak to use the local agent.".into());
    }
    let worker = runtime.managed_llama.status();
    let endpoint = worker
        .base_url
        .as_deref()
        .filter(|_| worker.running)
        .ok_or("Start an installed model in Local Models first.")?;
    let model = worker
        .model_name
        .as_deref()
        .ok_or("Choose a local model first.")?;
    if policy.local_server_url.is_some() {
        return Err("Select the bundled model in Local Models first.".into());
    }
    let resources = app.path().resource_dir().map_err(|e| e.to_string())?;
    let installed = resources
        .join(LLAMA_SERVER_REL)
        .canonicalize()
        .map_err(|_| "The bundled model engine is missing.")?;
    let running_bin = worker
        .binary_path
        .as_deref()
        .and_then(|p| Path::new(p).canonicalize().ok());
    let allowed_wrapper = crate::linux_llama_bwrap_wrapper_path()
        .and_then(|p| p.canonicalize().ok());
    if running_bin.as_ref() != Some(&installed) && (allowed_wrapper.is_none() || running_bin != allowed_wrapper) {
        return Err("This action requires Cloak’s bundled model engine.".into());
    }
    let index = runtime.rag_index.clone();
    let id = folder_id.clone();
    let q = question.to_owned();
    let (root, hits) = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let mut db = index.lock().map_err(|_| "Library unavailable.")?;
        db.reindex_folder(&id).map_err(|e| e.to_string())?;
        let root = db
            .folder_summary(&id)
            .map_err(|e| e.to_string())?
            .ok_or("Select an approved folder.")?
            .path;
        let hits = db
            .scoped_search(Some(&id), &q, 12)
            .map_err(|e| e.to_string())?;
        Ok((PathBuf::from(root), hits))
    })
    .await
    .map_err(|e| e.to_string())??;
    if *revoked.borrow() {
        return Err("The model or privacy settings changed. Ask again.".into());
    }
    // The starter model selected the first source even when no source answered the question.
    if worker.model_id.as_deref() == Some("smollm2-360m-instruct") {
        check_sources(&runtime, &folder_id, &root, &hits)?;
        return Ok(LibraryAnswer::TextSearch(hits));
    }
    if hits.is_empty() {
        return Ok(LibraryAnswer::ModelSelection(Vec::new()));
    }
    let valid = || {
        let current = runtime.managed_llama.status();
        if current != worker || runtime.door_state.config() != policy {
            return Err("The model or privacy settings changed. Ask again.".to_string());
        }
        check_sources(&runtime, &folder_id, &root, &hits)
    };
    let client = LocalLoopbackClient::new(endpoint).map_err(|e| e.to_string())?;
    let helper = resources.join(WORKSPACE_AGENT_REL);
    let ids = workspace_agent::select(
        &helper,
        question,
        model,
        hits.len(),
        revoked,
        valid,
        || {
            valid()?;
            Ok(hits.iter().map(|hit| hit.snippet.clone()).collect())
        },
        |body: Value| {
            let client = &client;
            async move {
                let bytes = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
                let response = client
                    .chat_completions(&bytes)
                    .await
                    .map_err(|e| e.to_string())?;
                serde_json::from_slice(&response).map_err(|e| e.to_string())
            }
        },
    )
    .await?;
    valid()?;
    ids.iter()
        .map(|id| {
            id.checked_sub(1)
                .and_then(|i| hits.get(i))
                .cloned()
                .ok_or_else(|| "The agent selected an unknown passage.".into())
        })
        .collect::<Result<_, _>>()
        .map(LibraryAnswer::ModelSelection)
}
