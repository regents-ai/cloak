//! A local client owns its assignment. The task ID is never an access token.
use super::{
    AppSelection, ContextBackend, DelegateTarget, DoorFailure, DoorRoute, PreparedDelegation,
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
const MAX_ROUTES: usize = 32;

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
    host: Option<String>,
    alternatives: Vec<CloudChoice>,
    tools: Vec<String>,
}

pub fn tool_definition() -> Value {
    let mut def = super::tool_definition();
    def["name"] = json!("cloak_assign");
    def["description"] = json!(concat!(
        "Run a bounded Nanocode agent task. Supply a fresh UUID and prompt to start. Local by default. ",
        "For cloud, set provider and model or supply roundRobin. App permissions and limits apply on every call. ",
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
    let slugs = DoorRoute::ALL
        .into_iter()
        .filter(|r| r.is_cloud() && *r != DoorRoute::BoundlessX402)
        .map(DoorRoute::as_str)
        .collect::<Vec<_>>();
    props["provider"]["examples"] = json!(slugs);
    props["provider"]["description"] = json!(
        "Provider slug. Use openrouter/<host> to require a single OpenRouter host, e.g. openrouter/darkbloom. No fallback."
    );
    props.insert("roundRobin".into(), json!({
        "type":"array","minItems":2,"maxItems":MAX_ROUTES,
        "description":"For target cloud only. Send the same ordered list on each start. Rotate once per task, never on retry.",
        "items":{"type":"object","additionalProperties":false,"required":["provider","model"],
            "properties":{
                "provider":{"type":"string","description":"Provider slug or openrouter/<host>"},
                "model":{"type":"string","minLength":1}
            }
        }
    }));
    props.insert("allowedTools".into(), json!({
        "type":"array","maxItems":MAX_READ_ACTIONS,"items":{"type":"string"},
        "description":"Optional read actions for this local task. Existing app permissions still apply."
    }));
    def
}

#[derive(PartialEq)]
pub(crate) struct CloudChoice {
    route: DoorRoute,
    host: Option<String>,
    model: String,
}

impl CloudChoice {
    fn parse(pair: &serde_json::Map<String, Value>) -> Result<Self, DoorFailure> {
        let invalid =
            || DoorFailure::invalid("Each route needs a specific cloud provider and model.");
        let (route, host) = match pair
            .get("provider")
            .and_then(Value::as_str)
            .and_then(|s| s.strip_prefix("openrouter/"))
        {
            Some(host)
                if !host.is_empty()
                    && host.len() <= 64
                    && cloak_core::PrivacyShield::detect_secrets(host).is_empty()
                    && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
            {
                (DoorRoute::OpenRouter, Some(host.to_ascii_lowercase()))
            }
            Some(_) => {
                return Err(DoorFailure::invalid(
                    "Use openrouter/ followed by a single host slug.",
                ));
            }
            None => (
                super::parse_provider(pair, DelegateTarget::Cloud)?.ok_or_else(invalid)?,
                None,
            ),
        };
        let model = super::parse_model(pair, DelegateTarget::Cloud)?
            .filter(|m| crate::server::is_concrete_model(m))
            .ok_or_else(invalid)?;
        Ok(Self { route, host, model })
    }
}

/// Validate the same provider choices for tool discovery and execution.
pub(crate) fn cloud_choices(
    inputs: &serde_json::Map<String, Value>,
) -> Result<Vec<CloudChoice>, DoorFailure> {
    let cloud = match super::parse_target(inputs)? {
        DelegateTarget::Cloud => true,
        DelegateTarget::Local => false,
        DelegateTarget::Waterfall => {
            return Err(DoorFailure::invalid(
                "Choose a local model or a specific cloud provider and model.",
            ));
        }
    };
    let Some(value) = inputs.get("roundRobin") else {
        return if cloud {
            Ok(vec![CloudChoice::parse(inputs)?])
        } else {
            Ok(Vec::new())
        };
    };
    if !cloud || inputs.contains_key("provider") || inputs.contains_key("model") {
        return Err(DoorFailure::invalid(
            "Use roundRobin only with target cloud, without a separate provider or model.",
        ));
    }
    let rows = value
        .as_array()
        .filter(|r| (2..=MAX_ROUTES).contains(&r.len()))
        .ok_or_else(|| DoorFailure::invalid("Specify 2 to 32 cloud routes."))?;
    let mut routes = Vec::with_capacity(rows.len());
    for row in rows {
        let pair = row
            .as_object()
            .filter(|p| p.len() == 2)
            .ok_or_else(|| DoorFailure::invalid("Use only provider and model in a rotation."))?;
        let next = CloudChoice::parse(pair)?;
        if routes.contains(&next) {
            return Err(DoorFailure::invalid(
                "Choose distinct provider and model pairs.",
            ));
        }
        routes.push(next);
    }
    Ok(routes)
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
        let mut alternatives = cloud_choices(obj)?;
        obj.remove("roundRobin");
        if obj.keys().any(|k| {
            !matches!(
                k.as_str(),
                "prompt" | "target" | "provider" | "model" | "maxTokens"
            )
        }) {
            return Err(DoorFailure::invalid("Use only the documented task fields."));
        }
        let (profile, offline) = live_posture(backend);
        let mut host = None;
        if !alternatives.is_empty() {
            let first = alternatives.remove(0);
            obj.insert("provider".into(), json!(first.route.as_str()));
            obj.insert("model".into(), Value::String(first.model));
            host = first.host;
            for other in &alternatives {
                super::enforce_posture(DelegateTarget::Cloud, Some(other.route), profile, offline)?;
            }
        }
        let mut prepared = prepare_delegation(&args, profile, offline)?;
        if prepared.route_header.is_none() {
            return Err(DoorFailure::invalid(
                "Choose a specific provider and model for a cloud task.",
            ));
        }
        prepared.session_id = Some(task_id.to_string());
        if tools.len() > MAX_READ_ACTIONS
            || (!tools.is_empty() && prepared.target != DelegateTarget::Local)
            || tools.iter().any(|n| !can_assign(n, &Value::Null))
        {
            return Err(DoorFailure::forbidden(
                "tool_scope",
                "Choose up to eight supported read actions for a local task.",
            ));
        }
        Some(Run {
            backend: backend.clone(),
            app,
            name: name.to_owned(),
            prepared,
            host,
            alternatives,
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
    /// The ordered list is used only when the host reserves the task. Later calls use the pinned route.
    pub fn routes(&self) -> impl Iterator<Item = (&str, Option<&str>, &str)> {
        std::iter::once((
            self.requested_route().unwrap_or_default(),
            self.host.as_deref(),
            self.model(),
        ))
        .chain(
            self.alternatives
                .iter()
                .map(|r| (r.route.as_str(), r.host.as_deref(), r.model.as_str())),
        )
    }

    pub fn requested_host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    pub fn pin_next_route(&mut self, previous: Option<u64>) -> usize {
        let count = self.alternatives.len() + 1;
        let index = previous.map_or(0, |last| last.wrapping_add(1) as usize % count);
        if index > 0 {
            let choice = self.alternatives.swap_remove(index - 1);
            self.prepared.route_header = Some(choice.route.as_str().to_owned());
            self.prepared.requested_model = choice.model;
            self.host = choice.host;
        }
        self.alternatives.clear();
        index
    }

    pub fn model(&self) -> &str {
        &self.prepared.requested_model
    }
    pub fn requested_route(&self) -> Option<&str> {
        self.prepared.route_header.as_deref()
    }

    /// These come from the authenticated caller and the pinned route, never from task text.
    pub fn display_label(&self) -> String {
        if let Some(host) = self.requested_host() {
            return format!("{} · OpenRouter · {}", self.name, host);
        }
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

    /// Only for a read already in this task's allowlist. Tool execution checks again.
    pub fn read_access(&self, name: &str) -> &'static str {
        let required = domain_required_scopes(name, &Value::Null, false);
        crate::context_api::discovery::permission_state(
            required,
            self.backend.granted_scopes(self.app).as_deref(),
            &self.backend.pending_scopes(self.app),
        )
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
        let mut activity = None;
        let (mime, reply) = self
            .predict_with_activity(payload, || {}, &mut activity)
            .await?;
        Ok((mime, reply, activity))
    }

    /// Report dispatch and the activity independently of decoding or returning the answer.
    pub async fn predict_with_activity(
        &self,
        payload: &[u8],
        on_dispatch: impl FnOnce(),
        activity: &mut Option<AppSelection>,
    ) -> Result<(&'static str, Vec<u8>), DoorFailure> {
        check_context_request(self.app)?;
        let req = ResponsesBridge::translate_request(payload)?;
        let mut job = self.prepared.clone();
        let mut body: Value = serde_json::from_slice(&req.openai_bytes)
            .map_err(|_| DoorFailure::invalid("Invalid input."))?;
        let limits: Value = serde_json::from_slice(&job.request_body)
            .map_err(|_| DoorFailure::invalid("Invalid task."))?;
        body["max_tokens"] = limits["max_tokens"].clone();
        body["model"] = json!(self.model());
        if let Some(host) = self.requested_host() {
            body["provider"] =
                json!({"only":[host], "allow_fallbacks":false, "require_parameters":true});
        }
        if !self.is_local() {
            block_cloud_secrets(&body["messages"].to_string(), None)?;
        }
        job.request_body =
            serde_json::to_vec(&body).map_err(|_| DoorFailure::invalid("Invalid input."))?;
        authorize_prediction(
            &self.backend,
            self.app,
            &self.name,
            &job,
            self.requested_host(),
        )
        .await?;
        on_dispatch();
        let (status, response, selection) =
            invoke_completion(&self.backend, self.app, &job).await?;
        *activity = selection;
        check_context_request(self.app)?;
        if !status.is_success() {
            return Err(map_door_error_response(status, &response));
        }
        ResponsesBridge::translate_response_with_tools(
            &response,
            self.model(),
            req.streaming,
            Some(&req.tool_bindings),
        )
    }
}
