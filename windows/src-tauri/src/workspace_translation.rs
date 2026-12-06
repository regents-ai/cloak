use super::{CloakRuntime, extract_assistant_text, noted};
use cloak_door::LocalLoopbackClient;
use serde_json::json;
use std::sync::Arc;
use tauri::State;

const UNTRANSLATED: &str = "The local model could not translate. Check Local Models and try again.";

#[tauri::command]
pub async fn translate_workspace_text(
    runtime: State<'_, Arc<CloakRuntime>>,
    text: String,
    from: String,
    to: String,
) -> Result<String, String> {
    let languages = [
        "English",
        "French",
        "Spanish",
        "German",
        "Italian",
        "Portuguese",
    ];
    if !languages.contains(&from.as_str()) || !languages.contains(&to.as_str()) || from == to {
        return Err("Choose two different supported languages.".into());
    }
    if text.trim().is_empty() || text.len() > 4096 {
        return Err("Enter text under 4 KB.".into());
    }
    let mut revoked = runtime.workspace_runs.subscribe()?;
    let status = runtime.managed_llama.status();
    let endpoint = status
        .base_url
        .as_deref()
        .filter(|_| status.running)
        .ok_or("Start an installed instruction model in Local Models to translate offline.")?;
    let client = LocalLoopbackClient::new(endpoint).map_err(noted("translation", UNTRANSLATED))?;
    let body = serde_json::to_vec(&json!({
        "model":status.model_name,
        "temperature":0,
        "max_tokens":1536,
        "messages":[{"role":"system","content":format!("Translate the user's text from {from} into {to}. Return only the translation.")},{"role":"user","content":text}]
    })).map_err(noted("translation", "Cloak couldn't prepare this text. Try again."))?;
    let bytes = tokio::select! {
        _ = revoked.changed() => return Err("Workspace settings changed. Translate again.".into()),
        reply = client.chat_completions(&body) => reply.map_err(noted("translation", UNTRANSLATED))?,
    };
    if *revoked.borrow() || runtime.managed_llama.status() != status {
        return Err("The local model or workspace settings changed. Translate again.".into());
    }
    let text = extract_assistant_text(&bytes)
        .filter(|s| !s.trim().is_empty())
        .ok_or("The model returned an empty translation.")?;
    Ok(text)
}
