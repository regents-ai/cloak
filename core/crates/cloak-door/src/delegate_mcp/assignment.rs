//! A local client owns its assignment. The task ID is never an access token.
use super::{
    AppSelection, ContextBackend, DelegateTarget, DoorFailure, PreparedDelegation,
    authorize_prediction, block_cloud_secrets, check_context_request, invoke_completion,
    live_posture, map_door_error_response, prepare_delegation,
};
use crate::context_api::{dispatch_mcp_tool_call, domain_required_scopes, redact_remote_mcp_value};
use crate::responses::ResponsesBridge;
use cloak_core::{ContextPermissionScope, domain_needs_private_corpus, find_domain_for_tool};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

pub const MAX_TOOL_CALLS: u32 = 4;
const MAX_READ_ACTIONS: usize = 8;

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Start,
    Status,
    Pause,
    Step,
    Resume,
    Redirect,
    Stop,
}

pub struct Request {
    pub task_id: Uuid,
    pub app: Uuid,
    pub action: Action,
    pub prompt: String,
    pub run: Option<Run>,
}

/// Only the authenticated Door request can construct this transport.
pub struct Run {
    backend: Arc<dyn ContextBackend>,
    app: Uuid,
    name: String,
    prepared: PreparedDelegation,
    tools: Vec<String>,
}

pub fn tool_definition() -> Value {
    let mut def = super::tool_definition();
    def["name"] = json!("cloak_assign");
    def["description"] = json!(concat!(
        "Run one bounded Nanocode task. Supply a fresh UUID and prompt to start. Local by default. ",
        "Cloud needs an exact provider and model. Each prediction uses this app's permissions and limits. ",
        "Multiple calls may be billed. Boundless Base uses the separate payment review flow. ",
        "Use the same ID to inspect, pause, step, redirect, resume or stop. ",
        "A redirect resumes a paused task. Check status before retrying."
    ));
    let schema = &mut def["inputSchema"];
    schema["required"] = json!(["taskId", "action"]);
    let props = schema["properties"]
        .as_object_mut()
        .expect("delegate schema");
    props.retain(|k, _| {
        matches!(
            k.as_str(),
            "prompt" | "target" | "provider" | "model" | "maxTokens"
        )
    });
    props["maxTokens"]["description"] =
        json!("Output limit per model call, including any independent review.");
    props.insert("taskId".into(), json!({"type":"string","format":"uuid"}));
    props.insert("action".into(), json!({"type":"string","enum":["start","status","pause","step","resume","redirect","stop"]}));
    props.insert(
        "target".into(),
        json!({"type":"string","enum":["local","cloud"],"default":"local"}),
    );
    props.insert("allowedTools".into(), json!({
        "type":"array","maxItems":MAX_READ_ACTIONS,"items":{"type":"string"},
        "description":"Optional read actions for this local task. Existing app permissions still apply."
    }));
    def
}

pub(crate) async fn dispatch(
    backend: &Arc<dyn ContextBackend>,
    app: Uuid,
    name: &str,
    args: &Value,
) -> Result<Value, DoorFailure> {
    check_context_request(app)?;
    let mut args = args.clone();
    let obj = args
        .as_object_mut()
        .ok_or_else(|| DoorFailure::invalid("Expected an assignment."))?;
    let task_id = obj
        .remove("taskId")
        .and_then(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
        .filter(|id| !id.is_nil())
        .ok_or_else(|| DoorFailure::invalid("Choose a task UUID."))?;
    let action = serde_json::from_value(obj.remove("action").unwrap_or_default())
        .map_err(|_| DoorFailure::invalid("Choose a task action."))?;
    let prompt = if matches!(action, Action::Start | Action::Redirect) {
        super::parse_prompt(obj)?.to_owned()
    } else {
        String::new()
    };
    let run = if action == Action::Start {
        let tools: Vec<String> =
            serde_json::from_value(obj.remove("allowedTools").unwrap_or_else(|| json!([])))
                .map_err(|_| DoorFailure::invalid("Expected a list of tool names."))?;
        if obj.keys().any(|k| {
            !matches!(
                k.as_str(),
                "prompt" | "target" | "provider" | "model" | "maxTokens"
            )
        }) {
            return Err(DoorFailure::invalid("Use only the documented task fields."));
        }
        let (profile, offline) = live_posture(backend);
        let mut prepared = prepare_delegation(&args, profile, offline)?;
        if prepared.route_header.is_none()
            || prepared.target == DelegateTarget::Waterfall
            || (prepared.target == DelegateTarget::Cloud
                && prepared
                    .requested_model
                    .eq_ignore_ascii_case(super::DEFAULT_CLOUD_MODEL))
        {
            return Err(DoorFailure::invalid(
                "Choose a specific provider and model for a cloud task.",
            ));
        }
        if tools.len() > MAX_READ_ACTIONS
            || (!tools.is_empty() && prepared.target != DelegateTarget::Local)
            || tools.iter().any(|n| !can_assign(n, &Value::Null))
        {
            return Err(DoorFailure::forbidden(
                "tool_scope",
                "Choose up to eight supported read actions for a local task.",
            ));
        }
        prepared.session_id = Some(task_id.to_string());
        Some(Run {
            backend: backend.clone(),
            app,
            name: name.to_owned(),
            prepared,
            tools,
        })
    } else {
        if action == Action::Redirect {
            obj.remove("prompt");
        }
        if !obj.is_empty() {
            return Err(DoorFailure::invalid(
                "A running task cannot change its tools, route or model.",
            ));
        }
        None
    };
    backend
        .assignment(Request {
            task_id,
            app,
            action,
            prompt,
            run,
        })
        .await
}

/// An explicit read grant can never be reinterpreted as a draft, upload, or secondary delegation.
pub fn can_assign(name: &str, args: &Value) -> bool {
    find_domain_for_tool(name).is_some_and(|domain| {
        domain.read_tools.contains(&name)
            // This subscription can deliver an alert even though the catalog calls it a read.
            && name != "cloak_tm_notify_match"
            && !matches!(domain.sphere, "privateFunds" | "connectedApps")
            && !domain_needs_private_corpus(name)
            && domain_required_scopes(name, args, false)
                .iter()
                .all(|s| *s == ContextPermissionScope::ReadProjects)
    })
}

impl Run {
    pub fn model(&self) -> &str {
        &self.prepared.requested_model
    }
    pub fn requested_route(&self) -> Option<&str> {
        self.prepared.route_header.as_deref()
    }

    /// These come from the authenticated caller and the pinned route, never from task text.
    pub fn display_label(&self) -> String {
        match self
            .requested_route()
            .and_then(super::DoorRoute::from_cli_slug)
        {
            Some(route) => format!("{} · {}", self.name, route.display_name()),
            None => self.name.clone(),
        }
    }
    pub fn is_local(&self) -> bool {
        self.prepared.target == DelegateTarget::Local
    }
    pub fn allowed_tools(&self) -> &[String] {
        &self.tools
    }

    pub async fn read(&self, tool: &str, args: &Value) -> Result<Value, DoorFailure> {
        check_context_request(self.app)?;
        if !args.is_object() || !self.tools.iter().any(|t| t == tool) || !can_assign(tool, args) {
            return Err(DoorFailure::forbidden(
                "tool_scope",
                "This action is outside the task.",
            ));
        }
        let data = dispatch_mcp_tool_call(&self.backend, self.app, &self.name, tool, args, false)
            .await?
            .ok_or_else(|| DoorFailure::invalid("Unknown action."))?;
        check_context_request(self.app)?;
        redact_remote_mcp_value(data)
            .map(|(data, _)| data)
            .map_err(|_| DoorFailure::forbidden("redaction_failed", "Could not redact the result."))
    }

    /// Reuse delegation admission for each prediction, including the independent review.
    pub async fn predict(
        &self,
        payload: &[u8],
    ) -> Result<(&'static str, Vec<u8>, Option<AppSelection>), DoorFailure> {
        check_context_request(self.app)?;
        let req = ResponsesBridge::translate_request(payload)?;
        let mut job = self.prepared.clone();
        let mut body: Value = serde_json::from_slice(&req.openai_bytes)
            .map_err(|_| DoorFailure::invalid("Invalid input."))?;
        let limits: Value = serde_json::from_slice(&job.request_body)
            .map_err(|_| DoorFailure::invalid("Invalid task."))?;
        body["max_tokens"] = limits["max_tokens"].clone();
        body["model"] = json!(self.model());
        if !self.is_local() {
            block_cloud_secrets(&body["messages"].to_string(), None)?;
        }
        job.request_body =
            serde_json::to_vec(&body).map_err(|_| DoorFailure::invalid("Invalid input."))?;
        authorize_prediction(&self.backend, self.app, &self.name, &job).await?;
        let (status, response, selection) =
            invoke_completion(&self.backend, self.app, &job).await?;
        check_context_request(self.app)?;
        if !status.is_success() {
            return Err(map_door_error_response(status, &response));
        }
        let (mime, bytes) = ResponsesBridge::translate_response_with_tools(
            &response,
            self.model(),
            req.streaming,
            Some(&req.tool_bindings),
        )?;
        Ok((mime, bytes, selection))
    }
}
