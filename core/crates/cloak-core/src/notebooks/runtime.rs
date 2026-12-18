//! Cloak Notebook runtime isolation (Release Cut 1: Local-First):
//! strict trust-to-runtime lattice (SM-4), least-privilege agent permissions,
//! SHA-256 runtime-pack verification, and loopback 127.0.0.1 + 32-byte token launch specs.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use rand::Rng;
use serde::{Deserialize, Serialize};

use crate::notebooks::NotebookTrustLevel;
use crate::science::ScienceError;
use crate::security_profile::SecurityProfile;
use crate::taskmarket::sha256_hex_bytes;

pub const MARIMO_SANDBOX_HONESTY_NOTICE: &str = "marimo --sandbox / uv isolates Python packages ONLY — it does NOT sandbox host filesystem or network access.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotebookRuntimeKind {
    #[default]
    LocalPython,
    SealedVm,
    Wasm,
}

/// SM-4: Strict trust-to-runtime lattice (Wasm/Sealed trust NEVER elevates to LocalPython).
pub const fn trust_allows_runtime(trust: NotebookTrustLevel, runtime: NotebookRuntimeKind) -> bool {
    match (trust, runtime) {
        (NotebookTrustLevel::SourceOnly, _) => false,
        (NotebookTrustLevel::Wasm, NotebookRuntimeKind::Wasm) => true,
        (NotebookTrustLevel::Sealed, NotebookRuntimeKind::Wasm | NotebookRuntimeKind::SealedVm) => {
            true
        }
        (NotebookTrustLevel::LocalTrusted, _) => true,
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotebookNetworkPolicy {
    #[default]
    Off,
    ApprovedDomains(Vec<String>),
    UserApproved,
}

impl NotebookNetworkPolicy {
    pub fn label(&self) -> String {
        match self {
            Self::Off => "Off (Local-only)".into(),
            Self::ApprovedDomains(d) => format!("Approved domains ({})", d.join(", ")),
            Self::UserApproved => "User-approved outbound".into(),
        }
    }

    pub fn validate_for_profile(
        &self,
        profile: SecurityProfile,
        offline_enforced: bool,
    ) -> Result<(), ScienceError> {
        if *self != Self::Off && (offline_enforced || profile != SecurityProfile::PrivateCloud) {
            return Err(ScienceError::NetworkGateBlocked(
                "Notebook runtime networking is blocked under Local-only, Anon-only (Tor-only), and Offline Session profiles; only Network: Off is permitted.".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NotebookAgentPolicyPreset {
    Inspect,
    Suggest,
    Drive,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotebookPermission {
    pub read_source: bool,
    pub propose_edits: bool,
    pub commit_edits: bool,
    pub run_cells: bool,
    pub install_packages: bool,
    pub read_granted_files: bool,
    #[serde(default)]
    pub publish: bool,
    pub authorized_capability_fingerprint: Option<String>,
}

impl NotebookPermission {
    pub fn from_preset(
        preset: NotebookAgentPolicyPreset,
        capability_fingerprint: Option<String>,
    ) -> Self {
        match preset {
            NotebookAgentPolicyPreset::Inspect => Self {
                read_source: true,
                ..Default::default()
            },
            NotebookAgentPolicyPreset::Suggest => Self {
                read_source: true,
                propose_edits: true,
                ..Default::default()
            },
            NotebookAgentPolicyPreset::Drive => Self {
                read_source: true,
                propose_edits: true,
                commit_edits: true,
                run_cells: true,
                read_granted_files: true,
                authorized_capability_fingerprint: capability_fingerprint,
                ..Default::default()
            },
        }
    }

    pub fn is_run_authorized(&self, current_fingerprint: &str) -> bool {
        self.run_cells
            && self
                .authorized_capability_fingerprint
                .as_deref()
                .is_some_and(|fp| fp == current_fingerprint)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotebookRuntimePackManifest {
    pub pack_id: String,
    pub python_version: String,
    pub marimo_version: String,
    pub uv_version: String,
    pub binary_path: PathBuf,
    pub expected_sha256: String,
}

impl NotebookRuntimePackManifest {
    pub fn verify_fail_closed(&self) -> Result<String, ScienceError> {
        let bytes = fs::read(&self.binary_path)
            .map_err(|e| ScienceError::UnsafePath(format!("Notebook Runtime Pack missing: {e}")))?;
        let actual = sha256_hex_bytes(&bytes);
        if !actual.eq_ignore_ascii_case(self.expected_sha256.trim()) {
            return Err(ScienceError::UnsafePath(format!(
                "Notebook Runtime Pack tamper detected: expected {}, got {actual}",
                self.expected_sha256
            )));
        }
        Ok(actual)
    }
}

const FORBIDDEN_NOTEBOOK_ENV_KEYS: &[&str] = &[
    "PRIVATE_KEY",
    "WALLET_PRIVATE_KEY",
    "MNEMONIC",
    "SEED_PHRASE",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "VENICE_API_KEY",
    "NEAR_API_KEY",
    "OPENROUTER_API_KEY",
    "CLOAK_API_KEY",
    "AWS_SECRET_ACCESS_KEY",
    "SSH_AUTH_SOCK",
    "KEYCHAIN_PASSWORD",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarimoServerLaunchSpec {
    pub document_id: String,
    pub runtime_kind: NotebookRuntimeKind,
    pub host: String,
    pub port: u16,
    pub ephemeral_token: String,
    pub loopback_url: String,
    pub workspace_dir: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub wallet_signing_allowed: bool,
    pub marimo_sandbox_is_not_host_isolation: bool,
    pub honesty_notice: String,
}

impl MarimoServerLaunchSpec {
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        document_id: &str,
        notebook_path: &Path,
        workspace_dir: &Path,
        trust: NotebookTrustLevel,
        runtime_kind: NotebookRuntimeKind,
        network_policy: &NotebookNetworkPolicy,
        security_profile: SecurityProfile,
        offline_enforced: bool,
        port: u16,
        app_mode_read_only: bool,
    ) -> Result<Self, ScienceError> {
        if trust == NotebookTrustLevel::SourceOnly {
            return Err(ScienceError::ApprovalRequired(
                "Notebook is SourceOnly (untrusted). Choose WASM, Sealed, or LocalTrusted before execution.".into(),
            ));
        }
        if !trust_allows_runtime(trust, runtime_kind) {
            return Err(ScienceError::ApprovalRequired(format!(
                "Trust level {trust:?} does not permit launching runtime {runtime_kind:?}."
            )));
        }
        network_policy.validate_for_profile(security_profile, offline_enforced)?;
        let mut raw = [0u8; 32];
        rand::rng().fill_bytes(&mut raw);
        let ephemeral_token = hex::encode(raw);
        let bind_port = if port == 0 {
            std::net::TcpListener::bind("127.0.0.1:0")
                .and_then(|l| l.local_addr())
                .map(|a| a.port())
                .unwrap_or(27180)
        } else {
            port
        };
        let tmp_dir = workspace_dir.join("tmp");
        crate::storage::make_owner_only_dir(&tmp_dir)
            .map_err(|e| ScienceError::JournalPersistence(e.to_string()))?;
        let args = [
            if app_mode_read_only { "run" } else { "edit" },
            &notebook_path.to_string_lossy(),
            "--host",
            "127.0.0.1",
            "--port",
            &bind_port.to_string(),
            "--headless",
            "--token",
            "--token-password",
            &ephemeral_token,
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let mut env = BTreeMap::from([
            ("HOME".into(), workspace_dir.to_string_lossy().into_owned()),
            ("TMPDIR".into(), tmp_dir.to_string_lossy().into_owned()),
            (
                "PATH".into(),
                "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin".into(),
            ),
            ("CLOAK_NOTEBOOK_ID".into(), document_id.into()),
            ("CLOAK_NOTEBOOK_NETWORK".into(), network_policy.label()),
            ("CLOAK_WALLET_ACCESS".into(), "forbidden".into()),
        ]);
        if *network_policy == NotebookNetworkPolicy::Off {
            env.insert("NO_PROXY".into(), "127.0.0.1,localhost".into());
            env.insert("HTTP_PROXY".into(), "http://127.0.0.1:0".into());
            env.insert("HTTPS_PROXY".into(), "http://127.0.0.1:0".into());
        }
        for key in FORBIDDEN_NOTEBOOK_ENV_KEYS {
            env.remove(*key);
        }
        Ok(Self {
            document_id: document_id.into(),
            runtime_kind,
            host: "127.0.0.1".into(),
            port: bind_port,
            loopback_url: format!("http://127.0.0.1:{bind_port}/?access_token={ephemeral_token}"),
            ephemeral_token,
            workspace_dir: workspace_dir.to_path_buf(),
            args,
            env,
            wallet_signing_allowed: false,
            marimo_sandbox_is_not_host_isolation: true,
            honesty_notice: MARIMO_SANDBOX_HONESTY_NOTICE.into(),
        })
    }

    pub fn has_forbidden_secret_env(&self) -> bool {
        self.env.keys().any(|k| {
            let up = k.to_ascii_uppercase();
            FORBIDDEN_NOTEBOOK_ENV_KEYS.iter().any(|f| up.contains(f))
        })
    }
}

pub fn compute_capability_fingerprint(
    deps: &[String],
    granted_paths: &[String],
    net: &NotebookNetworkPolicy,
) -> String {
    sha256_hex_bytes(
        format!("deps={deps:?}|files={granted_paths:?}|net={}", net.label()).as_bytes(),
    )
}
