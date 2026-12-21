//! Hardened worker launch contract stripping dangerous defaults (`PRD §6-§7`).
//! Live wire framing, tool correlation, and cancellation run through `cloak-agent-client`.

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const DEFAULT_MAX_FRAME_BYTES: usize = 1024 * 1024;
pub const WORKER_NEUTRAL_MODEL_ALIAS: &str = "cloak-local-model";
pub const MAX_SUBTASK_DELEGATION_DEPTH: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerProfile {
    ProjectAgent,
    SelectPassages,
}

impl WorkerProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProjectAgent => "project_agent",
            Self::SelectPassages => "select_passages",
        }
    }

    pub const fn baseline_tools(self) -> &'static [&'static str] {
        match self {
            Self::ProjectAgent => &["read_file", "propose_patch"],
            Self::SelectPassages => &["read_passages"],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelAliasBinding {
    pub session_alias: String,
    pub real_model_id: String,
    pub route_id: String,
    pub wire_protocol: String,
}

impl ModelAliasBinding {
    pub fn bind_session(route_id: &str, real_model_id: &str) -> Self {
        Self {
            session_alias: WORKER_NEUTRAL_MODEL_ALIAS.to_owned(),
            real_model_id: real_model_id.to_owned(),
            route_id: route_id.to_owned(),
            wire_protocol: "openai_responses_v1_via_cloakdoor".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeModePolicy {
    pub enabled: bool,
    pub max_steps: u8,
    pub max_output_bytes: usize,
    pub allow_writes: bool,
    pub allow_external_calls: bool,
    pub requires_execution_guest: bool,
}

impl Default for CodeModePolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            max_steps: 6,
            max_output_bytes: 128 * 1024,
            allow_writes: false,
            allow_external_calls: false,
            requires_execution_guest: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerLaunchContract {
    pub profile: WorkerProfile,
    pub tools_without_defaults: bool,
    pub allowed_tools: Vec<String>,
    pub model_alias: ModelAliasBinding,
    pub disable_ambient_config: bool,
    pub disable_user_home: bool,
    pub disable_auto_runner_discovery: bool,
    pub disable_shell_warmup: bool,
    pub disable_host_computer_use: bool,
    pub inherited_provider_creds: bool,
    pub direct_network: bool,
    pub memory_only_external_store: bool,
    pub code_mode: CodeModePolicy,
    pub max_frame_bytes: usize,
    pub max_subtask_depth: u8,
}

impl WorkerLaunchContract {
    pub fn for_project_agent(route_id: &str, model_id: &str, tools_enabled: bool) -> Self {
        let allowed_tools = if tools_enabled {
            WorkerProfile::ProjectAgent
                .baseline_tools()
                .iter()
                .map(|s| (*s).to_owned())
                .collect()
        } else {
            Vec::new()
        };
        Self {
            profile: WorkerProfile::ProjectAgent,
            tools_without_defaults: true,
            allowed_tools,
            model_alias: ModelAliasBinding::bind_session(route_id, model_id),
            disable_ambient_config: true,
            disable_user_home: true,
            disable_auto_runner_discovery: true,
            disable_shell_warmup: true,
            disable_host_computer_use: true,
            inherited_provider_creds: false,
            direct_network: false,
            memory_only_external_store: true,
            code_mode: CodeModePolicy::default(),
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            max_subtask_depth: MAX_SUBTASK_DELEGATION_DEPTH,
        }
    }

    pub fn verify_hardened(&self) -> Result<(), ProtocolError> {
        if !self.tools_without_defaults
            || !self.disable_ambient_config
            || !self.disable_user_home
            || !self.disable_auto_runner_discovery
            || !self.disable_shell_warmup
            || !self.disable_host_computer_use
            || self.inherited_provider_creds
            || self.direct_network
            || !self.memory_only_external_store
            || self.model_alias.session_alias != WORKER_NEUTRAL_MODEL_ALIAS
            || self.code_mode.allow_writes
            || self.code_mode.allow_external_calls
            || self.max_subtask_depth > MAX_SUBTASK_DELEGATION_DEPTH
        {
            return Err(ProtocolError::UnsafeLaunchContract);
        }
        let baseline = self.profile.baseline_tools();
        for tool in &self.allowed_tools {
            if !baseline.contains(&tool.as_str()) {
                return Err(ProtocolError::DisallowedTool(tool.clone()));
            }
        }
        if self.profile == WorkerProfile::SelectPassages && self.code_mode.enabled {
            return Err(ProtocolError::UnsafeLaunchContract);
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("disallowed worker tool '{0}'")]
    DisallowedTool(String),
    #[error("worker launch contract left a dangerous default enabled")]
    UnsafeLaunchContract,
}
