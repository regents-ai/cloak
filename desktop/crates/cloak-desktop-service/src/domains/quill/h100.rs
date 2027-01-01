//! One bounded decision, made by a Cloak-managed engine. This never creates
//! a chat, consults personal context, enables tools or selects a cloud route.
use super::DesktopService;
use crate::domains::workspace_agent::runtime::{
    ActiveRunCancel, LocalEndpointPlan, resolve_builtin_local_endpoint, start_local_model,
};
use cloak_core::predict::h100::Run;
use cloak_door::LocalLoopbackClient;
use std::{sync::Arc, time::Duration};

const NEED_MODEL: &str = "Choose an installed on-device model in Chat, then run again.";
const CHANGED: &str = "The local model changed. Run again.";
const FAILED: &str = "The on-device model couldn’t answer. Check it in Chat and retry.";

pub(super) fn assess(svc: &DesktopService, run: &mut Run, current: impl Fn() -> bool) {
    let Some(prices) = &run.prices else {
        return;
    };
    if prices.days == 31 || !current() {
        return;
    }
    let prompt = prices.decision_prompt();
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| FAILED.to_owned())
        .and_then(|rt| {
            rt.block_on(async {
                tokio::time::timeout(Duration::from_secs(90), choose(svc, prompt, current))
                    .await
                    .map_err(|_| "The on-device model timed out. Run again.".to_owned())?
            })
        });
    run.decide(result);
}

async fn choose(
    svc: &DesktopService,
    prompt: String,
    current: impl Fn() -> bool,
) -> Result<(String, String), String> {
    let catalog = svc.refresh_local_models_off_lock();
    let (choice, llama, mlx) = {
        let g = svc.lock_inner();
        let wa = &g.workspace_agent;
        let active = wa
            .active_thread()
            .filter(|t| t.effective_route_id() == "local");
        let choice = wa.resolve_explicit_selection(
            "local",
            active.and_then(|t| t.effective_model_id()),
            active.map_or("", |t| t.effective_model_name()),
        );
        (
            choice,
            Arc::clone(&wa.managed_llama),
            wa.managed_mlx_endpoint.clone(),
        )
    };
    let plan = resolve_builtin_local_endpoint(
        (
            choice.model_id.as_deref(),
            &choice.display_name,
            &choice.display_name,
        ),
        None,
        svc.door_rt().door_state.config().free_memory.after(),
        &catalog,
        &llama,
        mlx.as_ref(),
    )
    .map_err(|_| NEED_MODEL)?;
    if !current() {
        return Err(CHANGED.into());
    }
    let (url, name) = match plan {
        LocalEndpointPlan::AutoStart(auto) => {
            start_local_model(svc, &llama, auto, &ActiveRunCancel::new(0, 0))
                .await
                .map_err(|_| FAILED)?
        }
        LocalEndpointPlan::Running {
            url,
            observed_model,
        } => (url, observed_model),
        _ => return Err(NEED_MODEL.into()),
    };
    let managed = mlx.as_ref().filter(|m| m.base_url == url);
    let status = llama.status();
    let valid = || {
        current()
            && match managed {
                Some(m) => {
                    svc.managed_mlx_endpoint().as_ref() == Some(m) && m.live_identity().is_some()
                }
                None => {
                    status.running
                        && status.base_url.as_deref() == Some(&url)
                        && llama.status() == status
                }
            }
    };
    if !valid() {
        return Err(CHANGED.into());
    }
    let client = match managed.and_then(|m| m.client.as_ref()) {
        Some(handle) => handle.0.upgrade().ok_or(CHANGED)?,
        None => Arc::new(LocalLoopbackClient::new(url.clone()).map_err(|_| CHANGED)?),
    };
    let mut body = serde_json::json!({
        "model":name,"temperature":0,"max_tokens":16,
        "messages":[{"role":"user","content": prompt}],
        "chat_template_kwargs":{"enable_thinking":false}
    });
    if managed.is_none() {
        body["grammar"] = r#"root ::= "WEEK" | "MONTH" | "WAIT""#.into();
    }
    let raw = body.to_string();
    let answer = client
        .stream_chat_completions(raw.as_bytes(), |_| {})
        .await
        .map_err(|_| FAILED)?;
    if !valid() {
        return Err(CHANGED.into());
    }
    Ok((name, answer))
}
