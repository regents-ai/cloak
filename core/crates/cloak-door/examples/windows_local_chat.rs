//! Exercise the same download, integrity check, process manager, and loopback client as the desktop app.
use cloak_core::models::verify_installed_model;
use cloak_core::{download_model_files, find_curated_model, inspect_model_on_disk};
use cloak_door::{
    LocalLoopbackClient, ManagedLlamaConfig, ManagedLlamaRuntime, locate_llama_server,
};
use serde_json::{Value, json};
use std::error::Error;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let phase = args.next().ok_or("expected download or chat phase")?;
    let output = PathBuf::from(args.next().ok_or("expected QA output directory")?);
    let models = output.join("models");
    let spec = find_curated_model("smollm2-360m-instruct", None)?;
    if phase == "download" {
        let status = download_model_files(&models, &spec, |_| {}).await?;
        assert!(status.installed);
        return Ok(());
    }
    assert_eq!(phase, "chat");
    // The workflow blocks non-loopback outbound connections after the single model download.
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()?;
    assert!(
        http.head("https://huggingface.co").send().await.is_err(),
        "QA network isolation was ineffective"
    );
    verify_installed_model(&models, &spec)?;
    let installed = inspect_model_on_disk(&models, spec.clone());
    let weights = installed.weights_path.ok_or("missing GGUF")?;
    let binary = locate_llama_server().ok_or("packaged worker missing")?;
    assert!(binary.ends_with("llama-runtime/llama-server.exe"));
    let runtime = ManagedLlamaRuntime::new();
    let mut cfg = ManagedLlamaConfig::new(&spec.id, &spec.display_name, &weights);
    cfg.ctx_size = spec.context_tokens;
    let mut turns = Vec::new();
    for prompt in ["What is two plus two?", "Name one fruit."] {
        let status = runtime.start(cfg.clone()).await?;
        let client = LocalLoopbackClient::new(status.base_url.ok_or("failed to start")?)?;
        let body = json!({"model":spec.display_name, "temperature":0, "max_tokens":32,
            "messages":[{"role":"user","content":prompt}]});
        let reply: Value =
            serde_json::from_slice(&client.chat_completions(&serde_json::to_vec(&body)?).await?)?;
        let text = reply["choices"][0]["message"]["content"]
            .as_str()
            .ok_or("missing generated text")?;
        assert!(!text.trim().is_empty());
        turns.push(json!({"prompt":prompt, "reply":text, "backend":status.gpu_backend.label(), "summary":status.summary,
                          "completionTokens":reply["usage"]["completion_tokens"]}));
        assert!(!runtime.stop().running);
        assert!(
            client.fetch_models().await.is_err(),
            "model server remained alive after Stop"
        );
    }
    // Change one byte in this disposable runner's GGUF. A size check alone would accept it.
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&weights)?;
    let mut first = [0u8; 1];
    file.read_exact(&mut first)?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&[first[0] ^ 1])?;
    drop(file);
    assert!(matches!(
        verify_installed_model(&models, &spec),
        Err(cloak_core::ModelError::ModifiedModel(_))
    ));
    let mut file = std::fs::OpenOptions::new().write(true).open(&weights)?;
    file.write_all(&first)?;
    drop(file);
    verify_installed_model(&models, &spec)?;
    let proof = json!({"runtime":"llama.cpp b12858", "model":spec.display_name, "revision":spec.revision,
                       "modelBytes":spec.total_bytes, "sha256":spec.files[0].sha256, "turns":turns,
                       "downloadedOnce":true, "outboundBlocked":true, "corruptedModelRejected":true});
    std::fs::write(
        output.join("local-chat.json"),
        serde_json::to_vec_pretty(&proof)?,
    )?;
    println!("{proof}");
    Ok(())
}
