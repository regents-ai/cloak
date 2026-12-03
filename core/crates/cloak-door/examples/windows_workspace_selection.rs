//! Run the real installed helper protocol and the production bundled model manager on an isolated runner.
#[path = "../../../../windows/src-tauri/src/workspace_agent.rs"]
mod workspace_agent;
use cloak_core::{find_curated_model, inspect_model_on_disk, models::verify_installed_model};
use cloak_door::{LocalLoopbackClient, ManagedLlamaConfig, ManagedLlamaRuntime};
use serde_json::{Value, json};
use std::{
    error::Error,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::{process::Command, sync::watch};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let helper = PathBuf::from(std::env::args_os().nth(1).ok_or("helper path required")?);
    let proof = PathBuf::from(
        std::env::args_os()
            .nth(2)
            .ok_or("proof directory required")?,
    );
    let spec = find_curated_model("smollm2-360m-instruct", None)?;
    let models = proof.join("models");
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
        calls.fetch_add(1, Ordering::SeqCst);
        let bytes = serde_json::to_vec(&body);
        let client = &client;
        async move {
            let reply = client
                .chat_completions(&bytes.map_err(|e| e.to_string())?)
                .await
                .map_err(|e| e.to_string())?;
            serde_json::from_slice(&reply).map_err(|e| e.to_string())
        }
    };
    let cases = [
        (
            "Which passage gives the location of the picnic in Cedar Park?",
            [
                "The pottery class meets on Saturday.",
                "The picnic starts at noon in Cedar Park.",
            ],
            vec![2],
        ),
        (
            "What time does the repair counter close?",
            [
                "The repair counter closes at five in the evening.",
                "The shuttle takes passengers to East Pier.",
            ],
            vec![1],
        ),
        (
            "What is the membership fee?",
            [
                "The handbook is available as a PDF.",
                "Board meetings take place on Thursdays.",
            ],
            vec![],
        ),
    ];
    let mut results = Vec::new();
    for (question, sources, expected) in &cases {
        let actual = workspace_agent::select(
            &helper,
            question,
            &spec.display_name,
            sources.len(),
            allowed.clone(),
            || Ok(()),
            || Ok(sources.iter().map(|s| (*s).to_owned()).collect()),
            complete,
        )
        .await?;
        results.push(
            json!({"question":question,"sources":sources,"expected":expected,"selected":actual}),
        );
    }
    std::fs::write(
        proof.join("relevance.json"),
        serde_json::to_vec_pretty(&results)?,
    )?;
    for case in &results {
        assert_eq!(case["selected"], case["expected"], "{case}");
    }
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
    println!("{result}");
    Ok(())
}
