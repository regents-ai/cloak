//! Run the real installed helper protocol and the production bundled model manager on an isolated runner.
#[path = "../../../../windows/src-tauri/src/workspace_agent.rs"]
mod workspace_agent;
use cloak_core::{find_curated_model, inspect_model_on_disk, models::verify_installed_model};
use cloak_door::{LocalLoopbackClient, ManagedLlamaConfig, ManagedLlamaRuntime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    error::Error,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::{process::Command, sync::watch};

#[derive(Deserialize, Serialize)]
struct Candidate {
    id: String,
    name: String,
    repo: String,
    revision: String,
    file: String,
    bytes: u64,
    sha256: String,
    license: String,
}

#[derive(Deserialize)]
struct Case {
    question: String,
    sources: Vec<String>,
    expected: Vec<usize>,
}

// These receipts contain synthetic QA cases only. Keep private reasoning out of logs.
async fn completion_receipt(
    client: &LocalLoopbackClient,
    body: &Value,
    file: &Path,
) -> Result<Value, String> {
    let started = std::time::Instant::now();
    let bytes = serde_json::to_vec(body).map_err(|e| e.to_string())?;
    let bytes = client
        .chat_completions(&bytes)
        .await
        .map_err(|e| e.to_string())?;
    let reply: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let content = reply
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .unwrap_or("");
    let reasoning = reply
        .pointer("/choices/0/message/reasoning_content")
        .and_then(Value::as_str)
        .unwrap_or("");
    let evidence = json!({
        "contentJson":serde_json::from_str::<Value>(content).ok(),
        "contentBytes":content.len(), "reasoningBytes":reasoning.len(),
        "contentHasThinkTag":content.contains("<think>"),
        "finishReason":reply.pointer("/choices/0/finish_reason"),
        "maxTokens":body["max_tokens"], "template":body["chat_template_kwargs"],
        "usage":reply["usage"], "timings":reply["timings"], "wallMs":started.elapsed().as_millis(),
    });
    std::fs::write(
        file,
        serde_json::to_vec_pretty(&evidence).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(reply)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let helper = PathBuf::from(std::env::args_os().nth(1).ok_or("helper path required")?);
    let proof = PathBuf::from(
        std::env::args_os()
            .nth(2)
            .ok_or("proof directory required")?,
    );
    let id = std::env::args().nth(3).ok_or("model ID required")?;
    let candidates: Vec<Candidate> = serde_json::from_str(include_str!(
        "../../../../windows/workspace-agent/qualification/models.json"
    ))?;
    let candidate = candidates
        .into_iter()
        .find(|m| m.id == id)
        .ok_or("unknown qualification model")?;
    // A trial candidate stays outside the app's catalog until it passes the same real helper.
    let mut spec = find_curated_model("smollm2-360m-instruct", None)?;
    spec.id = candidate.id.clone();
    spec.display_name = candidate.name.clone();
    spec.manifest_name = candidate.id.clone();
    spec.total_bytes = candidate.bytes;
    spec.repo = candidate.repo.clone();
    spec.revision = candidate.revision.clone();
    spec.files = vec![cloak_core::ModelFileSpec {
        path: candidate.file.clone(),
        remote_path: candidate.file.clone(),
        source_repo: candidate.repo.clone(),
        source_revision: candidate.revision.clone(),
        size: candidate.bytes,
        sha256: candidate.sha256.clone(),
    }];
    let models = proof.join("models");
    if std::env::args().nth(4).as_deref() == Some("download") {
        cloak_core::download_model_files(&models, &spec, |_| {}).await?;
        std::fs::write(
            proof.join("model.json"),
            serde_json::to_vec_pretty(&candidate)?,
        )?;
        return Ok(());
    }
    verify_installed_model(&models, &spec)?;
    let installed = inspect_model_on_disk(&models, spec.clone());
    let worker = ManagedLlamaRuntime::new();
    let mut cfg = ManagedLlamaConfig::new(
        &spec.id,
        &spec.display_name,
        installed.weights_path.ok_or("missing model")?,
    );
    cfg.ctx_size = 4096;
    let status = worker.start(cfg).await?;
    let client = LocalLoopbackClient::new(status.base_url.ok_or("missing model URL")?)?;
    let (cancel, allowed) = watch::channel(false);
    let passages = || Ok(vec!["The picnic starts at noon in Cedar Park.".to_owned()]);
    let calls = AtomicUsize::new(0);
    let complete = |body: Value| {
        let index = calls.fetch_add(1, Ordering::SeqCst);
        let compare_defaults = id == "qwen3-4b" && index == 0;
        let proof = &proof;
        let client = &client;
        async move {
            if compare_defaults {
                let mut defaults = body.clone();
                defaults
                    .as_object_mut()
                    .unwrap()
                    .remove("chat_template_kwargs");
                completion_receipt(client, &defaults, &proof.join("default-template.json")).await?;
            }
            completion_receipt(
                client,
                &body,
                &proof.join(format!("completion-{index:02}.json")),
            )
            .await
        }
    };
    let cases: Vec<Case> = serde_json::from_str(include_str!(
        "../../../../windows/workspace-agent/qualification/cases.json"
    ))?;
    let mut results = Vec::new();
    for case in &cases {
        let result = workspace_agent::select(
            &helper,
            &case.question,
            &spec.display_name,
            case.sources.len(),
            allowed.clone(),
            || Ok(()),
            || Ok(case.sources.clone()),
            complete,
        )
        .await;
        let record = match result {
            Ok(ids) => json!({"selected":ids,"pass":ids == case.expected}),
            Err(error) => json!({"error":error,"pass":false}),
        };
        results.push(json!({"question":case.question,"sources":case.sources,"expected":case.expected,"result":record}));
    }
    std::fs::write(
        proof.join("relevance.json"),
        serde_json::to_vec_pretty(&results)?,
    )?;
    let correct = results
        .iter()
        .filter(|row| row["result"]["pass"] == true)
        .count();
    println!(
        "{correct}/{} exact source selections for {}",
        cases.len(),
        spec.display_name
    );
    assert_eq!(calls.load(Ordering::SeqCst), cases.len());
    let missing = helper.with_file_name("missing-workspace-helper.exe");
    assert!(
        workspace_agent::select(
            &missing,
            "Where?",
            &spec.display_name,
            1,
            allowed.clone(),
            || Ok(()),
            passages,
            complete
        )
        .await
        .is_err()
    );
    assert!(
        workspace_agent::select(
            &helper,
            "Where?",
            &spec.display_name,
            1,
            allowed.clone(),
            || Ok(()),
            || Err("Collection was removed.".into()),
            complete
        )
        .await
        .is_err()
    );
    #[cfg(windows)]
    {
        let crash = workspace_agent::select(
            &helper,
            "Where?",
            &spec.display_name,
            1,
            allowed.clone(),
            || Ok(()),
            passages,
            |_| async {
                let script = r#"$worker = @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$env:CLOAK_QA_PID" | Where-Object { $_.ExecutablePath -eq $env:CLOAK_QA_HELPER }); if ($worker.Count -ne 1) {exit 1}; Stop-Process -Id $worker[0].ProcessId -Force"#;
                let status = Command::new("powershell.exe")
                    .args(["-NoProfile", "-NonInteractive", "-Command", script])
                    .env("CLOAK_QA_PID", std::process::id().to_string())
                    .env("CLOAK_QA_HELPER", &helper)
                    .status()
                    .await
                    .map_err(|e| e.to_string())?;
                if !status.success() {
                    return Err("Could not terminate the test's own helper.".into());
                }
                std::future::pending::<Result<Value, String>>().await
            },
        );
        assert!(
            tokio::time::timeout(Duration::from_secs(30), crash)
                .await?
                .unwrap_err()
                .contains("disconnected")
        );
    }
    let held = workspace_agent::select(
        &helper,
        "Where?",
        &spec.display_name,
        1,
        allowed.clone(),
        || Ok(()),
        passages,
        |_| async {
            cancel.send(true).unwrap();
            std::future::pending::<Result<Value, String>>().await
        },
    );
    assert!(
        tokio::time::timeout(Duration::from_secs(30), held)
            .await?
            .unwrap_err()
            .contains("stopped")
    );
    assert_eq!(calls.load(Ordering::SeqCst), cases.len());
    // The OS supplies no parent stdin to this separate instance. It must stop without opening a local model.
    let child = Command::new(&helper)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .output()
        .await?;
    assert!(!child.status.success());
    worker.stop();
    let result = json!({"model":spec.display_name,"engine":status.gpu_backend.label(),"cases":results,
        "actualCompletions":calls.load(Ordering::SeqCst),"collectionRemovalStoppedRun":true,"revokedDuringModelCall":true,
        "helperCrashStoppedCall":cfg!(windows),"missingHelperFailed":true,"disconnectedParentFailed":true,"egressFirewallBlocked":true});
    std::fs::write(
        proof.join("source-selection.json"),
        serde_json::to_vec_pretty(&result)?,
    )?;
    assert_eq!(
        correct,
        cases.len(),
        "See relevance.json for case-by-case results."
    );
    println!("{result}");
    Ok(())
}
