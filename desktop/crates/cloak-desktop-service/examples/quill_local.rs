//! Local Quill transport for an isolated Realtime-Bench episode.
//! This process has no mouse, screen capture or task tools. The parent supplies observations.
use cloak_core::security_profile::DoorRoute;
use cloak_door::{
    LoopbackUpstreamAdapter, ManagedLlamaConfig, ManagedLlamaRuntime, StreamEvent, UpstreamAdapter,
};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, BufRead},
    time::Instant,
};

const ALIAS: &str = "quill-local-vision";

async fn infer(upstream: &LoopbackUpstreamAdapter, line: &str) -> Result<Value, &'static str> {
    let mut request: Value = serde_json::from_str(line).map_err(|_| "invalid request")?;
    request["model"] = json!(ALIAS);
    request["stream"] = json!(true);
    request["stream_options"] = json!({"include_usage":true});
    let start = Instant::now();
    let mut stream = upstream
        .complete_stream(DoorRoute::Local, request.to_string().into_bytes(), "", None)
        .await
        .map_err(|_| "local inference unavailable")?;
    let mut text = String::new();
    let mut tokens = None;
    let mut first_ms = None;
    while let Some(event) = stream.recv().await {
        match event {
            StreamEvent::TextDelta { text: part } => {
                first_ms.get_or_insert_with(|| start.elapsed().as_millis());
                text.push_str(&part);
            }
            StreamEvent::UsageUpdate { usage, .. } => tokens = Some(usage),
            StreamEvent::Completed {
                finish_reason,
                usage,
                ..
            } => {
                let counts = usage.or(tokens);
                return Ok(json!({
                    "text": text, "finish": finish_reason, "first_ms": first_ms,
                    "elapsed_ms": start.elapsed().as_millis(),
                    "input_tokens": counts.as_ref().and_then(|t| t.prompt_tokens),
                    "output_tokens": counts.as_ref().and_then(|t| t.completion_tokens),
                }));
            }
            StreamEvent::Failed { .. } | StreamEvent::Cancelled { .. } => break,
            _ => {}
        }
    }
    Err("local inference interrupted")
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [engine, weights, projector] = args.as_slice() else {
        return Err("usage: quill_local LLAMA_SERVER WEIGHTS MMPROJ|--text".into());
    };
    let mut cfg = ManagedLlamaConfig::new(ALIAS, ALIAS, weights);
    cfg.binary_override = Some(engine.into());
    if projector != "--text" {
        cfg.mmproj_path = Some(projector.into());
    }
    if env::var("QUILL_DEVICE").as_deref() == Ok("cpu") {
        cfg.preferred_device = Some("none".into());
        cfg.n_gpu_layers = Some(0);
    }
    cfg.parallel_slots = 1;
    cfg.ctx_size = 4096;
    let runtime = ManagedLlamaRuntime::new();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let status = rt.block_on(runtime.start(cfg))?;
    let upstream = LoopbackUpstreamAdapter::new(status.base_url)?;
    println!(
        "{}",
        json!({"ready":status.running, "vision":status.has_vision_mmproj})
    );
    for line in io::stdin().lock().lines() {
        let result = rt
            .block_on(infer(&upstream, &line?))
            .unwrap_or_else(|e| json!({"error":e}));
        println!("{result}");
    }
    runtime.stop();
    Ok(())
}
