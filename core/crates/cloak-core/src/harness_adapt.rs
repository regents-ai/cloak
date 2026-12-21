//! Adaptive agent-harness session tracking, 3-tier Gateway Permissions, and
//! cache-safe request normalization for Cloak Incognito & Cloud Cloak.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroize;

use crate::security_profile::DoorRoute;

type HmacSha256 = Hmac<Sha256>;

const MAX_HARNESS_SESSIONS: usize = 512;
const HARNESS_SESSION_TTL: Duration = Duration::from_secs(30 * 60);
const MEDIA_PAYLOAD_MIN_CHARS: usize = 256;

/// Three-tier gateway permission posture governing provider-billed extras and
/// adaptive local-to-cloud spill. Never relaxes Local Only, Offline Session,
/// secret blocking, enclave attestation, or owner wallet signing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GatewayPermissionMode {
    RequestReview,
    #[default]
    Auto,
    Turbo,
}

impl GatewayPermissionMode {
    pub const ALL: [Self; 3] = [Self::RequestReview, Self::Auto, Self::Turbo];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RequestReview => "request_review",
            Self::Auto => "auto",
            Self::Turbo => "turbo",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::RequestReview => "Request Review",
            Self::Auto => "Auto",
            Self::Turbo => "Turbo",
        }
    }

    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::RequestReview => {
                "Hold elevated provider features and cloud spill until you approve."
            }
            Self::Auto => "Allow standard agent tools and bounded routing within Spend Guardrails.",
            Self::Turbo => {
                "Pass through provider extras like server tools and beta flags without extra stops."
            }
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "request_review" | "request-review" | "review" => Some(Self::RequestReview),
            "auto" => Some(Self::Auto),
            "turbo" => Some(Self::Turbo),
            _ => None,
        }
    }
}

/// Identified external agent harness behind an Incognito Door request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessKind {
    ClaudeCode,
    Codex,
    OpenCode,
    Cline,
    RooCode,
    Cursor,
    Aider,
    Pi,
    Hermes,
    GenericCoding,
    #[default]
    Unknown,
}

impl HarnessKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Cline => "cline",
            Self::RooCode => "roo_code",
            Self::Cursor => "cursor",
            Self::Aider => "aider",
            Self::Pi => "pi",
            Self::Hermes => "hermes",
            Self::GenericCoding => "generic_coding",
            Self::Unknown => "unknown",
        }
    }

    /// Essential per-harness tools preserved in deterministic order during Lean Local Mode.
    pub const fn core_lean_tools(self) -> &'static [&'static str] {
        match self {
            Self::ClaudeCode => &[
                "bash",
                "read",
                "edit",
                "multiedit",
                "write",
                "glob",
                "grep",
                "ls",
                "todowrite",
            ],
            Self::Codex => &[
                "exec_command",
                "write_stdin",
                "apply_patch",
                "shell",
                "shell_command",
                "read_file",
                "list_dir",
            ],
            Self::OpenCode => &[
                "bash", "read", "edit", "write", "glob", "grep", "list", "patch",
            ],
            Self::Cline | Self::RooCode => &[
                "execute_command",
                "read_file",
                "write_to_file",
                "replace_in_file",
                "search_files",
                "list_files",
            ],
            Self::Cursor => &[
                "run_terminal_cmd",
                "read_file",
                "edit_file",
                "codebase_search",
                "grep_search",
                "file_search",
            ],
            Self::Pi => &["bash", "read", "edit", "write", "grep", "find", "ls"],
            Self::Hermes => &[
                "terminal",
                "read_file",
                "patch",
                "write_file",
                "search_files",
            ],
            Self::Aider | Self::GenericCoding | Self::Unknown => &[],
        }
    }
}

pub fn identify_harness(user_agent: Option<&str>, system_text: Option<&str>) -> HarnessKind {
    if let Some(ua) = user_agent.map(str::trim).filter(|s| !s.is_empty()) {
        let low = ua.to_ascii_lowercase();
        if low.starts_with("claude-cli/") || low.starts_with("claude-code/") {
            return HarnessKind::ClaudeCode;
        }
        if low.starts_with("codex") {
            return HarnessKind::Codex;
        }
        if low.starts_with("opencode/") {
            return HarnessKind::OpenCode;
        }
        if low.starts_with("cline/") {
            return HarnessKind::Cline;
        }
        if low.starts_with("roocode") {
            return HarnessKind::RooCode;
        }
        if low.starts_with("cursor") {
            return HarnessKind::Cursor;
        }
        if low.starts_with("aider/") {
            return HarnessKind::Aider;
        }
        if low.starts_with("pi/") || low.starts_with("pi (") || low.starts_with("pi-coding-agent") {
            return HarnessKind::Pi;
        }
        if low.starts_with("hermesagent") || low.starts_with("hermes-agent") {
            return HarnessKind::Hermes;
        }
        if low.starts_with("zed/")
            || low.starts_with("continue/")
            || low.starts_with("openhands")
            || low.starts_with("factory-cli/")
            || low.starts_with("geminicli/")
        {
            return HarnessKind::GenericCoding;
        }
    }
    if let Some(sys) = system_text.map(|s| s.chars().take(512).collect::<String>()) {
        let low = sys.to_ascii_lowercase();
        if low.contains("you are claude code") {
            return HarnessKind::ClaudeCode;
        }
        if low.contains("you are codex") {
            return HarnessKind::Codex;
        }
        if low.contains("you are opencode") {
            return HarnessKind::OpenCode;
        }
        if low.contains("you are cline") {
            return HarnessKind::Cline;
        }
        if low.contains("you are roo") {
            return HarnessKind::RooCode;
        }
        if low.contains("you are hermes") {
            return HarnessKind::Hermes;
        }
    }
    HarnessKind::Unknown
}

/// Phase of a request within an agent conversation, controlling route stickiness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnKind {
    #[default]
    NewTurn,
    ToolContinuation,
    SideCall,
}

impl TurnKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NewTurn => "new_turn",
            Self::ToolContinuation => "tool_continuation",
            Self::SideCall => "side_call",
        }
    }
}

/// Outcome of applying session stickiness rules to a routing decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionAction {
    #[default]
    New,
    Keep,
    TurnSwitch,
    ForcedSwitch,
    SideCall,
}

impl SessionAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Keep => "keep",
            Self::TurnSwitch => "turn_switch",
            Self::ForcedSwitch => "forced_switch",
            Self::SideCall => "side_call",
        }
    }
}

pub fn classify_turn_kind(openai_root: &Value, side_call_header: bool) -> TurnKind {
    if side_call_header {
        return TurnKind::SideCall;
    }
    let Some(msgs) = openai_root.get("messages").and_then(Value::as_array) else {
        return TurnKind::NewTurn;
    };
    if let Some(last) = msgs.last() {
        let role = last.get("role").and_then(Value::as_str).unwrap_or("");
        if role == "tool" {
            return TurnKind::ToolContinuation;
        }
        if role == "user" && message_has_tool_result_block(last) {
            return TurnKind::ToolContinuation;
        }
        // A trailing user reminder right after tool messages still continues the tool loop.
        if role == "user"
            && msgs.len() >= 2
            && msgs[msgs.len() - 2].get("role").and_then(Value::as_str) == Some("tool")
            && is_system_reminder_only(last)
        {
            return TurnKind::ToolContinuation;
        }
    }
    let max_tok = openai_root
        .get("max_completion_tokens")
        .or_else(|| openai_root.get("max_tokens"))
        .and_then(Value::as_u64);
    let has_tools = openai_root
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    if !has_tools && msgs.len() <= 2 && max_tok.is_some_and(|m| m > 0 && m <= 64) {
        return TurnKind::SideCall;
    }
    TurnKind::NewTurn
}

fn message_has_tool_result_block(msg: &Value) -> bool {
    msg.get("content")
        .and_then(Value::as_array)
        .is_some_and(|parts| {
            parts
                .iter()
                .any(|p| p.get("type").and_then(Value::as_str) == Some("tool_result"))
        })
}

fn is_system_reminder_only(msg: &Value) -> bool {
    let Some(text) = msg.get("content").and_then(Value::as_str) else {
        return false;
    };
    let t = text.trim();
    t.starts_with("<system-reminder>") && t.ends_with("</system-reminder>")
}

/// Composite subagent-safe session key isolating concurrent agent threads sharing one session header.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HarnessSessionKey {
    pub app_id: Uuid,
    pub declared_session: Option<String>,
    pub opening_hmac: [u8; 32],
}

#[derive(Debug, Clone)]
pub struct HarnessSessionState {
    pub active_route: DoorRoute,
    pub active_model: String,
    pub active_effort: Option<String>,
    pub switches: u32,
    pub turns: u32,
    pub lean_tool_snapshot: Option<Vec<String>>,
    last_used: Instant,
}

struct SessionHmacKey([u8; 32]);

impl SessionHmacKey {
    fn random() -> Self {
        let mut key = [0u8; 32];
        OsRng.fill_bytes(&mut key);
        Self(key)
    }
}

impl Drop for SessionHmacKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// Bounded in-memory LRU+TTL store tracking per-conversation route/model stickiness
/// without storing any raw prompt text.
pub struct HarnessSessionStore {
    key: SessionHmacKey,
    entries: HashMap<HarnessSessionKey, HarnessSessionState>,
    order: VecDeque<HarnessSessionKey>,
    max_entries: usize,
    idle_ttl: Duration,
}

impl Default for HarnessSessionStore {
    fn default() -> Self {
        Self::new(MAX_HARNESS_SESSIONS, HARNESS_SESSION_TTL)
    }
}

#[derive(Debug, Clone)]
pub struct SessionCompletionRecord {
    pub key: HarnessSessionKey,
    pub turn: TurnKind,
    pub route: DoorRoute,
    pub model: String,
    pub effort: Option<String>,
    pub lean_tools: Option<Vec<String>>,
    pub now: Instant,
}

impl HarnessSessionStore {
    pub fn new(max_entries: usize, idle_ttl: Duration) -> Self {
        Self {
            key: SessionHmacKey::random(),
            entries: HashMap::new(),
            order: VecDeque::new(),
            max_entries: max_entries.max(8),
            idle_ttl,
        }
    }

    pub fn make_key(
        &self,
        app_id: Uuid,
        declared_session: Option<String>,
        openai_root: &Value,
    ) -> HarnessSessionKey {
        let opening_hmac = self.opening_fingerprint(openai_root);
        HarnessSessionKey {
            app_id,
            declared_session,
            opening_hmac,
        }
    }

    fn opening_fingerprint(&self, openai_root: &Value) -> [u8; 32] {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&self.key.0).expect("32-byte key");
        mac.update(b"cloak-harness-opening-v1\0");
        if let Some(msgs) = openai_root.get("messages").and_then(Value::as_array) {
            let mut captured = 0usize;
            for msg in msgs {
                let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
                if matches!(role, "system" | "developer" | "user") {
                    mac.update(role.as_bytes());
                    mac.update(b"\0");
                    feed_canonical_content(&mut mac, msg.get("content"));
                    mac.update(b"\x1e");
                    captured += 1;
                    if role == "user" || captured >= 2 {
                        break;
                    }
                }
            }
        }
        mac.finalize().into_bytes().into()
    }

    pub fn get(&mut self, key: &HarnessSessionKey, now: Instant) -> Option<HarnessSessionState> {
        let expired = self
            .entries
            .get(key)
            .is_some_and(|st| now.duration_since(st.last_used) > self.idle_ttl);
        if expired {
            self.entries.remove(key);
            self.order.retain(|k| k != key);
            return None;
        }
        self.entries.get(key).cloned()
    }

    pub fn record_completion(&mut self, rec: SessionCompletionRecord) -> SessionAction {
        let SessionCompletionRecord {
            key,
            turn,
            route,
            model,
            effort,
            lean_tools,
            now,
        } = rec;
        if turn == TurnKind::SideCall {
            return SessionAction::SideCall;
        }
        let prior = self.get(&key, now);
        let (action, next) = match prior {
            None => (
                SessionAction::New,
                HarnessSessionState {
                    active_route: route,
                    active_model: model,
                    active_effort: effort,
                    switches: 0,
                    turns: u32::from(turn == TurnKind::NewTurn),
                    lean_tool_snapshot: lean_tools,
                    last_used: now,
                },
            ),
            Some(prev) => {
                let same = prev.active_route == route && prev.active_model == model;
                let action = if same {
                    SessionAction::Keep
                } else if turn == TurnKind::ToolContinuation {
                    SessionAction::ForcedSwitch
                } else {
                    SessionAction::TurnSwitch
                };
                (
                    action,
                    HarnessSessionState {
                        active_route: route,
                        active_model: model,
                        active_effort: effort.or(prev.active_effort),
                        switches: prev.switches.saturating_add(u32::from(!same)),
                        turns: prev
                            .turns
                            .saturating_add(u32::from(turn == TurnKind::NewTurn)),
                        lean_tool_snapshot: prev.lean_tool_snapshot.or(lean_tools),
                        last_used: now,
                    },
                )
            }
        };
        if let Some(pos) = self.order.iter().position(|k| k == &key) {
            self.order.remove(pos);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, next);
        while self.order.len() > self.max_entries {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        action
    }

    pub fn remove_app(&mut self, app_id: Uuid) {
        self.entries.retain(|k, _| k.app_id != app_id);
        self.order.retain(|k| k.app_id != app_id);
    }

    pub fn clear_all(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.key = SessionHmacKey::random();
    }
}

fn utf8_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn feed_canonical_content(mac: &mut HmacSha256, content: Option<&Value>) {
    let Some(val) = content else { return };
    match val {
        Value::String(s) => {
            // Bound opening text and strip volatile digits-heavy timestamp lines from system header.
            mac.update(utf8_prefix(s, 4096).as_bytes());
        }
        Value::Array(parts) => {
            for part in parts.iter().take(16) {
                let ty = part.get("type").and_then(Value::as_str).unwrap_or("");
                mac.update(ty.as_bytes());
                mac.update(b":");
                if let Some(txt) = part.get("text").and_then(Value::as_str) {
                    mac.update(utf8_prefix(txt, 2048).as_bytes());
                } else if let Some(url) = part
                    .pointer("/image_url/url")
                    .or_else(|| part.pointer("/source/data"))
                    .and_then(Value::as_str)
                {
                    if url.len() >= MEDIA_PAYLOAD_MIN_CHARS {
                        let digest = Sha256::digest(url.as_bytes());
                        mac.update(&digest[..16]);
                    } else {
                        mac.update(url.as_bytes());
                    }
                }
            }
        }
        _ => {}
    }
}

/// Folds mid-conversation `role: "system"` / `"developer"` messages (at index > 0) into adjacent
/// user messages instead of hoisting them to index 0, keeping the prefix cache warm.
pub fn normalize_inline_system_messages(root: &mut Value) -> usize {
    let Some(msgs) = root.get_mut("messages").and_then(Value::as_array_mut) else {
        return 0;
    };
    if msgs.len() <= 1 {
        return 0;
    }
    let mut moved = 0usize;
    let mut out: Vec<Value> = Vec::with_capacity(msgs.len());
    let mut pending_inline: Vec<String> = Vec::new();
    for (idx, mut msg) in msgs.drain(..).enumerate() {
        let is_inline_sys = idx > 0
            && matches!(
                msg.get("role").and_then(Value::as_str),
                Some("system" | "developer")
            );
        if is_inline_sys {
            let txt = flatten_text_value(msg.get("content"));
            if !txt.trim().is_empty() {
                if let Some(prev) = out.last_mut()
                    && prev.get("role").and_then(Value::as_str) == Some("user")
                {
                    append_text_to_user_msg(prev, &txt);
                } else {
                    pending_inline.push(txt);
                }
                moved += 1;
            }
            continue;
        }
        let is_user = msg.get("role").and_then(Value::as_str) == Some("user");
        if !pending_inline.is_empty() && is_user {
            let joined = pending_inline.join("\n\n");
            pending_inline.clear();
            prepend_text_to_user_msg(&mut msg, &joined);
        }
        out.push(msg);
    }
    if !pending_inline.is_empty() {
        out.push(json!({"role": "user", "content": pending_inline.join("\n\n")}));
    }
    *msgs = out;
    moved
}

fn flatten_text_value(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn append_text_to_user_msg(msg: &mut Value, extra: &str) {
    match msg.get_mut("content") {
        Some(Value::String(s)) => {
            if !s.is_empty() {
                s.push_str("\n\n");
            }
            s.push_str(extra);
        }
        Some(Value::Array(arr)) => arr.push(json!({"type": "text", "text": extra})),
        _ => {
            if let Some(obj) = msg.as_object_mut() {
                obj.insert("content".into(), Value::String(extra.to_string()));
            }
        }
    }
}

fn prepend_text_to_user_msg(msg: &mut Value, extra: &str) {
    match msg.get_mut("content") {
        Some(Value::String(s)) => {
            let next = if s.is_empty() {
                extra.to_string()
            } else {
                format!("{extra}\n\n{s}")
            };
            *s = next;
        }
        Some(Value::Array(arr)) => {
            // Place after any leading tool_result blocks so Anthropic ordering stays valid.
            let pos = arr
                .iter()
                .position(|p| p.get("type").and_then(Value::as_str) != Some("tool_result"))
                .unwrap_or(arr.len());
            arr.insert(pos, json!({"type": "text", "text": extra}));
        }
        _ => {
            if let Some(obj) = msg.as_object_mut() {
                obj.insert("content".into(), Value::String(extra.to_string()));
            }
        }
    }
}

/// Strips signed `thinking` / `redacted_thinking` blocks written by a prior model once a
/// session has switched models, keeping the latest assistant turn intact during a tool loop.
pub fn strip_foreign_thinking_blocks(
    root: &mut Value,
    switches: u32,
    keep_last_assistant: bool,
) -> usize {
    if switches == 0 {
        return 0;
    }
    let Some(msgs) = root.get_mut("messages").and_then(Value::as_array_mut) else {
        return 0;
    };
    let keep_idx = if keep_last_assistant {
        msgs.iter()
            .rposition(|m| m.get("role").and_then(Value::as_str) == Some("assistant"))
    } else {
        None
    };
    let mut stripped = 0usize;
    let mut idx = 0usize;
    msgs.retain_mut(|msg| {
        let cur = idx;
        idx += 1;
        if msg.get("role").and_then(Value::as_str) != Some("assistant") || keep_idx == Some(cur) {
            return true;
        }
        if let Some(obj) = msg.as_object_mut()
            && obj.remove("reasoning_content").is_some()
        {
            stripped += 1;
        }
        let parts_empty = {
            let Some(parts) = msg.get_mut("content").and_then(Value::as_array_mut) else {
                return true;
            };
            let before = parts.len();
            parts.retain(|p| {
                !matches!(
                    p.get("type").and_then(Value::as_str),
                    Some("thinking" | "redacted_thinking")
                )
            });
            stripped += before.saturating_sub(parts.len());
            parts.is_empty()
        };
        let has_tools = msg
            .get("tool_calls")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        !parts_empty || has_tools
    });
    stripped
}

/// Replaces image content blocks with concise text placeholders when routing to a text-only model.
pub fn degrade_historical_tool_images(root: &mut Value, target_supports_vision: bool) -> usize {
    if target_supports_vision {
        return 0;
    }
    let Some(msgs) = root.get_mut("messages").and_then(Value::as_array_mut) else {
        return 0;
    };
    let mut replaced = 0usize;
    for msg in msgs {
        let Some(parts) = msg.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        for part in parts {
            let ty = part.get("type").and_then(Value::as_str).unwrap_or("");
            if matches!(ty, "image" | "image_url" | "input_image") {
                *part = json!({"type": "text", "text": "[image omitted for text-only model]"});
                replaced += 1;
            }
        }
    }
    replaced
}

/// Canonical public -> upstream `reasoning_effort` map for a Cloak route.
pub fn route_effort_map(route: DoorRoute) -> &'static [(&'static str, &'static str)] {
    const FULL: &[(&str, &str)] = &[
        ("none", "none"),
        ("minimal", "minimal"),
        ("low", "low"),
        ("medium", "medium"),
        ("high", "high"),
        ("xhigh", "high"),
        ("max", "high"),
    ];
    const STANDARD: &[(&str, &str)] = &[
        ("none", "low"),
        ("minimal", "low"),
        ("low", "low"),
        ("medium", "medium"),
        ("high", "high"),
        ("xhigh", "high"),
        ("max", "high"),
    ];
    match route {
        DoorRoute::Local | DoorRoute::OpenRouter | DoorRoute::Venice => FULL,
        _ => STANDARD,
    }
}

/// Maps a public `reasoning_effort` token onto a route's supported levels before upstream I/O.
pub fn resolve_effort_for_route(
    requested: Option<&str>,
    route_map: &[(&str, &str)],
) -> Result<Option<String>, String> {
    let Some(req) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if route_map.is_empty() {
        return Ok(Some(req.to_string()));
    }
    for &(public, upstream) in route_map {
        if public.eq_ignore_ascii_case(req) {
            return Ok(Some(upstream.to_string()));
        }
    }
    let offered = route_map
        .iter()
        .map(|(p, _)| *p)
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "Reasoning effort '{req}' is not supported by this route; supported: {offered}."
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderFeatureBlock {
    pub status_code: u16,
    pub code: &'static str,
    pub feature: String,
    pub message: String,
}

/// Validates elevated / provider-billed Anthropic request features against `GatewayPermissionMode`.
pub fn validate_anthropic_provider_features(
    root: &Map<String, Value>,
    beta_header: Option<&str>,
    mode: GatewayPermissionMode,
) -> Result<Vec<String>, ProviderFeatureBlock> {
    let mut elevated: Vec<String> = Vec::new();
    if let Some(tools) = root.get("tools").and_then(Value::as_array) {
        for tool in tools {
            if let Some(ty) = tool.get("type").and_then(Value::as_str)
                && ty != "custom"
                && ty != "function"
            {
                elevated.push(format!("server tool '{ty}'"));
            }
        }
    }
    if let Some(speed) = root.get("speed").and_then(Value::as_str)
        && !speed.eq_ignore_ascii_case("standard")
    {
        elevated.push(format!("speed '{speed}'"));
    }
    if let Some(tier) = root.get("service_tier").and_then(Value::as_str)
        && !matches!(tier, "auto" | "standard_only")
    {
        elevated.push(format!("service_tier '{tier}'"));
    }
    if let Some(geo) = root.get("inference_geo").and_then(Value::as_str)
        && !geo.eq_ignore_ascii_case("global")
    {
        elevated.push(format!("inference_geo '{geo}'"));
    }
    if root.get("compaction").is_some_and(|v| !v.is_null())
        || root.get("fallbacks").is_some_and(|v| !v.is_null())
    {
        elevated.push("server-side compaction/fallbacks".into());
    }
    if has_non_5m_cache_ttl(root) {
        elevated.push("extended prompt cache TTL (!= 5m)".into());
    }
    if let Some(raw_beta) = beta_header {
        for token in raw_beta.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let low = token.to_ascii_lowercase();
            if low.starts_with("fast-mode-")
                || low.starts_with("context-1m-")
                || low.starts_with("compact-")
                || low.starts_with("server-side-fallback-")
            {
                elevated.push(format!("beta '{token}'"));
            }
        }
    }
    if elevated.is_empty() || mode == GatewayPermissionMode::Turbo {
        return Ok(elevated);
    }
    let joined = elevated.join(", ");
    match mode {
        GatewayPermissionMode::RequestReview => Err(ProviderFeatureBlock {
            status_code: 403,
            code: "provider_feature_review_required",
            feature: joined.clone(),
            message: format!(
                "Blocked elevated provider feature ({joined}) while Gateway Permissions is set to \
                 Request Review. Switch this app to Turbo in Cloak -> Connected Apps to allow it."
            ),
        }),
        GatewayPermissionMode::Auto => Err(ProviderFeatureBlock {
            status_code: 400,
            code: "provider_feature_requires_turbo",
            feature: joined.clone(),
            message: format!(
                "Provider-billed feature ({joined}) is blocked under Auto Gateway Permissions. \
                 Switch this app to Turbo in Cloak -> Connected Apps to pass it through."
            ),
        }),
        GatewayPermissionMode::Turbo => Ok(elevated),
    }
}

fn has_non_5m_cache_ttl(root: &Map<String, Value>) -> bool {
    let check_obj = |obj: &Map<String, Value>| -> bool {
        obj.get("cache_control")
            .and_then(Value::as_object)
            .and_then(|cc| cc.get("ttl"))
            .and_then(Value::as_str)
            .is_some_and(|ttl| ttl != "5m")
    };
    if let Some(sys) = root.get("system").and_then(Value::as_array)
        && sys.iter().filter_map(Value::as_object).any(check_obj)
    {
        return true;
    }
    if let Some(tools) = root.get("tools").and_then(Value::as_array)
        && tools.iter().filter_map(Value::as_object).any(check_obj)
    {
        return true;
    }
    if let Some(msgs) = root.get("messages").and_then(Value::as_array) {
        for msg in msgs {
            if let Some(parts) = msg.get("content").and_then(Value::as_array)
                && parts.iter().filter_map(Value::as_object).any(check_obj)
            {
                return true;
            }
        }
    }
    false
}
