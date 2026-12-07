use super::{CloakRuntime, RagFolderDto};
use cloak_core::{
    RagHit,
    library_archive::{Collection, save_archive},
    rag::{LibraryDocument, verify_passage},
};
use serde::Serialize;
use std::{path::Path, sync::Arc};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

async fn work<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|_| "Library work was interrupted.".to_string())?
}

#[tauri::command]
pub async fn library_search(
    runtime: State<'_, Arc<CloakRuntime>>,
    folder_id: String,
    question: String,
) -> Result<Vec<RagHit>, String> {
    let index = runtime.rag_index.clone();
    let query_embedding = runtime.embed_query_if_ready(&question).await;
    work(move || {
        let mut db = index.lock().map_err(|_| "The Library is unavailable.")?;
        db.reindex_folder(&folder_id).map_err(|e| e.to_string())?;
        db.hybrid_search(Some(&folder_id), &question, query_embedding.as_deref(), 12)
            .map_err(|e| e.to_string())
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenewalSource {
    document: LibraryDocument,
    had_text: bool,
}

#[tauri::command]
pub async fn library_renewal(
    runtime: State<'_, Arc<CloakRuntime>>,
    folder_id: String,
    recipe_name: Option<String>,
) -> Result<Vec<RenewalSource>, String> {
    let index = runtime.rag_index.clone();
    let dir = runtime.data_dir.clone();
    work(move || {
        let mut db = index.lock().map_err(|_| "The Library is unavailable.")?;
        db.reindex_folder(&folder_id).map_err(|e| e.to_string())?;
        let docs = db
            .library_documents(&folder_id)
            .map_err(|e| e.to_string())?;
        let phrases: Vec<String> = match recipe_name {
            Some(name) => super::recipes::phrases(&dir, &name)?,
            None => [
                "renew",
                "notice of nonrenewal",
                "roll over",
                "rolls over",
                "extends automatically",
                "automatically extends",
                "successive terms",
                "notice of cancellation",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        };
        let phrases: Vec<_> = phrases.iter().map(|phrase| phrase.to_lowercase()).collect();
        Ok(docs
            .into_iter()
            .map(|mut document| {
                let had_text = !document.passages.is_empty();
                document.passages.retain(|p| {
                    let text = p.text.to_lowercase();
                    phrases.iter().any(|phrase| text.contains(phrase))
                });
                RenewalSource { document, had_text }
            })
            .collect())
    })
    .await
}

#[tauri::command]
pub async fn library_open_passage(
    runtime: State<'_, Arc<CloakRuntime>>,
    folder_id: String,
    path: String,
    citation: String,
    text: String,
) -> Result<String, String> {
    let index = runtime.rag_index.clone();
    work(move || {
        let db = index.lock().map_err(|_| "The Library is unavailable.")?;
        let root = db
            .folder_summary(&folder_id)
            .map_err(|e| e.to_string())?
            .ok_or("Select an approved folder.")?;
        let recorded = db
            .library_documents(&folder_id)
            .map_err(|e| e.to_string())?
            .into_iter()
            .any(|doc| {
                doc.relative_path == path
                    && doc
                        .passages
                        .iter()
                        .any(|p| p.citation == citation && p.text == text)
            });
        if !recorded
            || !verify_passage(Path::new(&root.path), &path, &citation, &text)
                .map_err(|e| e.to_string())?
        {
            return Err("This source changed. Search the collection again.".into());
        }
        Ok(text)
    })
    .await
}

#[tauri::command]
pub async fn library_export(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    folder_id: String,
    password: String,
) -> Result<bool, String> {
    let index = runtime.rag_index.clone();
    work(move || {
        let dialog = app
            .dialog()
            .file()
            .set_title("Export encrypted collection")
            .set_file_name("Collection.cloaklibrary")
            .add_filter("Cloak Library", &["cloaklibrary"]);
        let Some(path) = dialog.blocking_save_file() else {
            return Ok(false);
        };
        let path = path.into_path().map_err(|e| e.to_string())?;
        let mut db = index.lock().map_err(|_| "The Library is unavailable.")?;
        let bytes = Collection::from_folder(&mut db, &folder_id)?.seal(&password)?;
        save_archive(&path, &bytes)?;
        Ok(true)
    })
    .await
}

#[tauri::command]
pub async fn library_restore(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
    password: String,
) -> Result<Option<RagFolderDto>, String> {
    let rt = runtime.inner().clone();
    work(move || {
        let dialog = app
            .dialog()
            .file()
            .set_title("Open encrypted collection")
            .add_filter("Cloak Library", &["cloaklibrary"]);
        let Some(path) = dialog.blocking_pick_file() else {
            return Ok(None);
        };
        let collection =
            Collection::open(&path.into_path().map_err(|e| e.to_string())?, &password)?;
        let dialog = app.dialog().file().set_title("Choose restore destination");
        let Some(parent) = dialog.blocking_pick_folder() else {
            return Ok(None);
        };
        let result = collection.restore(&parent.into_path().map_err(|e| e.to_string())?)?;
        let folder = rt
            .add_rag_folder_internal(
                result
                    .to_str()
                    .ok_or("Restored source path is unavailable.")?,
            )
            .map_err(|e| {
                format!(
                    "Files restored to {}. Add the folder to Library to index it. {e}",
                    result.display()
                )
            })?;
        Ok(Some(folder))
    })
    .await
}
