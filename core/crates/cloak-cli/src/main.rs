use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand};
use cloak_core::{
    AgentAutoWirer, AiProfileCategory, AiProfileStore, BridgeAsset, CloakConfig,
    ConnectedAppRecord, ContextPermissionScope, CoverTrafficPolicy, CrossRailBridgePolicy,
    DEFAULT_DOOR_PORT, DetectedCodingTool, DoorRoute, EncryptedCredentialStore, FirewallLevel,
    LocalFolderRagIndex, LocalToolDetector, MCPAuditEntry, MCPAuditLogger, MCPFirewallDecision,
    MCPFirewallEngine, MCPFirewallPolicy, OpKind, PINNED_TAURI_UPDATER_PUBKEY, PermissionCenter,
    PermissionDuration, PlatformKind, PrepareOpRequest, PrimeModelProfile, PrivacyShieldPolicy,
    PrivateInboxSource, PrivateInboxStore, ReceiptBundleCheck, RegentsAccountManager, ScrubEngine,
    ScrubSecretHit, SecretStore, SecurityProfile, SiwaEndpointConfig, SiwaIdentityManager,
    SiwaServiceAction, SpendLedger, SpendPolicy, TaskCheckSpec, GrantCaller,
    ScanOutcome, TaskFilter, TaskmarketController, autofit_context_tokens, check_gguf_model,
    check_hyperv_preflight, check_model_updates, constant_time_eq, control, default_models_dir,
    default_user_overrides_path, delete_model_preserving_shared_sidecars, detect_gpu_backend,
    detect_system_memory_gib, download_model_files_from_base, find_curated_model,
    formal_verification_catalog, generate_app_api_key, is_valid_evm_address, load_curated_catalog,
    load_user_model_overrides, local_weight_search_roots, locate_tor_binary,
    moe_offload_override_arg, parse_gguf_header_path, parse_rich_task_detail, parse_rich_task_list,
    parse_usd_to_micro, pinned_gguf_fingerprints, recommend_model_for_task, regents_account_trust_line,
    run_secret_firewall_demo, scan_installed_models, sha256_file_hex, storage,
    verify_minisign_signature, verify_receipt_bundle_file, worker_sandbox_posture_summary,
};
use cloak_core::job_record::{self, RecordCheck};
use cloak_door::{
    CloudRouteSettings, CompositeUpstreamAdapter, DoorServer, DoorState, LoopbackUpstreamAdapter,
    MeshPeerConfig, MeshPeerRegistry, SenderSidecarClient, UpstreamAdapter,
    discover_loopback_servers, locate_llama_server, locate_sender_sidecar,
};
use serde::Serialize;
use serde_json::json;

/// Regents Cloak cross-platform CLI.
/// Structurally never logs or echoes raw secrets on check/audit paths.
#[derive(Debug, Parser)]
#[command(name = "cloak", version, about = "Regents Cloak — local-first AI privacy gateway, MCP firewall, and secret scrubber.")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Show the state and what to do next.
    Status(ControlArgs),
    /// Start, opening Cloak if it isn't open, and wait until it runs.
    Start(ControlArgs),
    /// Stop everything and stay paused until started again.
    Pause(ControlArgs),
    /// Start again from paused, checking everything first.
    Resume(ControlArgs),
    /// Stop everything and be ready to start again.
    Stop(ControlArgs),
    /// Run the startup check, then stop again.
    Verify(ControlArgs),
    /// Check this PC and every installed part.
    Doctor(ControlArgs),
    /// Run the localhost-only (127.0.0.1) Cloak Incognito OpenAI + Anthropic gateway.
    Serve(ServeArgs),
    /// Scrub secrets/PII from stdin or check files and staged Git diffs for leaked credentials.
    Scrub(ScrubArgs),
    /// Wrap a stdio MCP server behind Cloak's local Privacy Shield and tool policy firewall.
    McpProxy(McpProxyArgs),
    /// Bridge stdio MCP (JSON-RPC 2.0) to Cloak Incognito's Streamable HTTP /v1/context/mcp endpoint for any local or remote agent.
    McpBridge(McpBridgeArgs),
    /// Detect, wire, or unwire local coding agents (Claude Code, Codex, OpenCode, Goose, etc.).
    Agents { #[command(subcommand)] action: AgentsAction },
    /// Index and search local folders with SQLite FTS5 + Obsidian metadata (100% on-device).
    Rag { #[command(subcommand)] action: RagAction },
    /// Export or inspect portable password-encrypted `.cloakvault` wallet backups.
    Vault { #[command(subcommand)] action: VaultAction },
    /// Inspect, pull, load, update, and manage local GGUF models and `models.user.toml` overrides.
    Models { #[command(subcommand)] action: ModelsAction },
    /// Pair, inspect, and manage zero-trust Cloak Mesh remote GPU hosts (pinned TLS 1.3 + Ed25519).
    Mesh { #[command(subcommand)] action: MeshAction },
    /// Validate or fetch Relay.link cross-rail bridge quotes across Arc, Base, Tempo, and Ethereum.
    Bridge { #[command(subcommand)] action: BridgeAction },
    /// Inspect managed Tor Expert Bundle discovery and cover traffic policy.
    Tor { #[command(subcommand)] action: TorAction },
    /// Run Windows HCS / Hyper-V sealed NIC-less Linux MicroVM preflight diagnostics.
    Hyperv { #[command(subcommand)] action: HypervAction },
    /// Inspect local build posture & formal verification catalog, or verify an exported CloudReceiptBundle.
    Trust { #[command(subcommand)] action: TrustAction },
    /// Report live privacy, firewall, Tor, worker-sandbox, and formal verification posture.
    Posture { #[arg(long)] config: Option<PathBuf>, #[arg(long)] json: bool },
    /// Verify a downloaded Windows/Linux Cloak installer's SHA-256 against a release feed or digest.
    VerifyRelease(VerifyReleaseArgs),
    /// Manage the Linux `systemd --user` background service (`cloakd.service`) for Cloak Incognito.
    Service { #[command(subcommand)] action: ServiceAction },
    /// Toggle the Regents Cloak Quick Bar in a running desktop session (ideal for Wayland WM shortcuts).
    Quickbar { #[arg(long)] app_bin: Option<PathBuf>, #[arg(long)] json: bool },
    /// Toggle the Regents Cloak 2-ring Radial Command Wheel in a running desktop session (ideal for Wayland WM shortcuts).
    Wheel { #[arg(long)] app_bin: Option<PathBuf>, #[arg(long)] json: bool },
    /// Manage your local Portable AI Profile (5 categories, Review Queue, JSON/Markdown import & export).
    Profile { #[arg(long)] data_dir: Option<PathBuf>, #[command(subcommand)] action: ProfileAction },
    /// Capture, list, and triage owner-only Private Inbox notes and files.
    Inbox { #[arg(long)] data_dir: Option<PathBuf>, #[command(subcommand)] action: InboxAction },
    /// Inspect, grant, revoke, and audit execution-boundary Personal Permission Center rules.
    Permissions { #[arg(long)] data_dir: Option<PathBuf>, #[command(subcommand)] action: PermissionsAction },
    /// Run zero-network local verification demos (such as Secret Firewall Demo 03).
    Demo { #[command(subcommand)] action: DemoAction },
    /// Interact with Cloak's supervised Taskmarket engine (JSON-first for agents & power users).
    Taskmarket { #[arg(long)] data_dir: Option<PathBuf>, #[command(subcommand)] action: TaskmarketAction },
    /// Manage native Cloak SIWA agent identities, Regents pairing, and grant-controlled typed signing.
    Siwa { #[arg(long)] data_dir: Option<PathBuf>, #[command(subcommand)] action: SiwaAction },
    /// Check a signed record of a Sealed VM job, or show this computer's record key.
    Record { #[command(subcommand)] action: RecordAction },
}

#[derive(Debug, Args)]
struct ControlArgs { #[arg(long)] json: bool }

#[derive(Debug, Args)]
struct ServeArgs {
    #[arg(long, default_value_t = DEFAULT_DOOR_PORT)] port: u16,
    #[arg(long)] local_url: Option<String>,
    #[arg(long)] route: Option<String>,
    #[arg(long)] profile: Option<String>,
    #[arg(long)] print_key: bool,
}

#[derive(Debug, Args)]
struct ScrubArgs {
    #[arg(long)] check: bool,
    #[arg(long)] staged: bool,
    #[arg(long)] install_hook: bool,
    #[arg(long)] mask_entities: bool,
    #[arg(long = "private-term")] private_terms: Vec<String>,
    #[arg(long)] json: bool,
    files: Vec<String>,
}

#[derive(Debug, Args)]
struct McpProxyArgs {
    #[arg(long)] read_only: bool,
    #[arg(long)] no_block_secrets: bool,
    #[arg(long)] no_scrub_responses: bool,
    #[arg(long)] mask_entities: bool,
    #[arg(long = "allow-tools")] allow_tools: Vec<String>,
    #[arg(long = "deny-tools")] deny_tools: Vec<String>,
    #[arg(long = "private-term")] private_terms: Vec<String>,
    #[arg(long)] audit_log: Option<PathBuf>,
    #[arg(long)] no_audit_log: bool,
    #[arg(long)] print_config: bool,
    #[arg(long)] server_name: Option<String>,
    #[arg(last = true)] command: Vec<String>,
}

#[derive(Debug, Args)]
struct McpBridgeArgs {
    /// Connected app/tool ID (e.g. goose, zed, continue, claude-code) whose owner-only API key is loaded automatically.
    #[arg(long)] app: Option<String>,
    /// Target Streamable HTTP MCP URL (defaults to http://127.0.0.1:<port>/v1/context/mcp).
    #[arg(long)] url: Option<String>,
    #[arg(long, default_value_t = DEFAULT_DOOR_PORT)] port: u16,
    /// Explicit bearer token (overrides wired app key; prefer --api-key-env or --app to avoid process-list exposure).
    #[arg(long)] api_key: Option<String>,
    /// Environment variable containing the Cloak API key or remote lease token (defaults to CLOAK_API_KEY).
    #[arg(long)] api_key_env: Option<String>,
    /// Optional Taskmarket task ID forwarded as X-Cloak-Task-Id for per-task Margin Guard & spend attribution.
    #[arg(long)] task: Option<String>,
    /// Optional TaskGrant ID forwarded as X-Cloak-Grant-Id.
    #[arg(long)] grant: Option<String>,
    /// Explicitly allow forwarding to a non-loopback HTTPS URL (e.g., Tailscale Serve).
    #[arg(long)] allow_remote_url: bool,
}

#[derive(Debug, Subcommand)]
enum AgentsAction {
    Detect { #[arg(long, default_value_t = DEFAULT_DOOR_PORT)] port: u16, #[arg(long)] json: bool },
    Wire {
        tool_id: String,
        #[arg(long, default_value_t = DEFAULT_DOOR_PORT)] port: u16,
        #[arg(long)] api_key: Option<String>,
        #[arg(long)] json: bool,
    },
    Unwire { tool_id: String, #[arg(long)] json: bool },
}

#[derive(Debug, Subcommand)]
enum RagAction {
    Index { path: PathBuf, #[arg(long)] db: Option<PathBuf>, #[arg(long)] json: bool },
    Search { query: String, #[arg(long, default_value_t = 6)] limit: usize, #[arg(long)] db: Option<PathBuf>, #[arg(long)] json: bool },
}

#[derive(Debug, Subcommand)]
enum VaultAction {
    Export { dest: PathBuf, #[arg(long)] passphrase_env: Option<String>, #[arg(long)] credentials: Option<PathBuf>, #[arg(long)] json: bool },
    Inspect { file: PathBuf, #[arg(long)] passphrase_env: Option<String>, #[arg(long)] json: bool },
}

#[derive(Debug, Subcommand)]
enum ModelsAction {
    List { #[arg(long)] models_dir: Option<PathBuf>, #[arg(long)] json: bool },
    Pull { model_id: String, #[arg(long)] models_dir: Option<PathBuf>, #[arg(long)] config: Option<PathBuf>, #[arg(long)] base_url: Option<String>, #[arg(long)] json: bool },
    Ps { #[arg(long, default_value_t = 600)] timeout_ms: u64, #[arg(long)] json: bool },
    Load { model_id: String, #[arg(long)] auto: bool, #[arg(long)] models_dir: Option<PathBuf>, #[arg(long)] ram_gib: Option<u64>, #[arg(long, default_value = "q8_0")] kv_type: String, #[arg(long, default_value_t = 4)] parallel: u32, #[arg(long)] json: bool },
    Unload { #[arg(long)] json: bool },
    Rm { model_id: String, #[arg(long)] models_dir: Option<PathBuf>, #[arg(long)] json: bool },
    Update { #[arg(long)] models_dir: Option<PathBuf>, #[arg(long)] config: Option<PathBuf>, #[arg(long)] base_url: Option<String>, #[arg(long)] json: bool },
    Inspect { path: PathBuf, #[arg(long)] json: bool },
    /// Warn when a .gguf file's turn-marker weights look edited; a catalogue fingerprint match is Verified without a scan.
    Check { path: PathBuf, #[arg(long)] json: bool },
    Overrides { #[arg(long)] path: Option<PathBuf>, #[arg(long)] json: bool },
    /// Show OS worker confinement posture, verified-first engine capabilities, and distribution coordinator state.
    ShareStatus { #[arg(long)] data_dir: Option<PathBuf>, #[arg(long)] json: bool },
    /// Offline-only inspection of a local .torrent file (v1 or OpenFace hybrid v1+v2) or magnet: URI (zero P2P sockets).
    InspectTorrent { input: String, #[arg(long)] json: bool },
    /// Search and locally audit OpenFace catalog entries (Ed25519 witness verify, pickle audit, SPDX rights).
    OpenfaceSearch {
        #[arg(default_value = "")] query: String,
        #[arg(long)] health: Option<String>,
        #[arg(long)] mirror: Option<String>,
        #[arg(long)] max_gb: Option<u64>,
        #[arg(long)] safe_only: bool,
        #[arg(long, default_value_t = 15)] limit: u32,
        #[arg(long)] config: Option<PathBuf>,
        #[arg(long)] json: bool,
    },
    /// Pack a local verified model directory into an OpenFace canonical Hybrid v1+v2 + ModelTorrent bundle.
    SharePack {
        source_dir: PathBuf,
        #[arg(long)] repo_id: String,
        #[arg(long)] revision: String,
        #[arg(long)] license: String,
        #[arg(long)] data_dir: Option<PathBuf>,
        #[arg(long)] json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum MeshAction {
    Status { #[arg(long)] registry: Option<PathBuf>, #[arg(long)] json: bool },
    Peers { #[arg(long)] registry: Option<PathBuf>, #[arg(long)] json: bool },
    Pair { #[arg(long)] id: String, #[arg(long)] name: String, #[arg(long)] url: String, #[arg(long)] spki_pin: String, #[arg(long)] pubkey: String, #[arg(long)] hmac_secret: Option<String>, #[arg(long)] tailscale_host: Option<String>, #[arg(long)] registry: Option<PathBuf>, #[arg(long)] json: bool },
    Unpair { id: String, #[arg(long)] registry: Option<PathBuf>, #[arg(long)] json: bool },
}

#[derive(Debug, Subcommand)]
enum BridgeAction {
    Quote {
        #[arg(long)] origin: String,
        #[arg(long)] destination: String,
        #[arg(long)] amount: String,
        #[arg(long)] user: Option<String>,
        #[arg(long)] recipient: Option<String>,
        #[arg(long)] sender_tcp: Option<String>,
        #[arg(long)] json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum TorAction { Status { #[arg(long)] data_dir: Option<PathBuf>, #[arg(long)] json: bool } }

#[derive(Debug, Subcommand)]
enum HypervAction { Check { #[arg(long)] data_dir: Option<PathBuf>, #[arg(long)] json: bool } }

#[derive(Debug, Subcommand)]
enum TrustAction {
    Status { #[arg(long)] config: Option<PathBuf>, #[arg(long)] json: bool },
    Verify { path: PathBuf, #[arg(long)] json: bool },
}

#[derive(Debug, Subcommand)]
enum RecordAction {
    /// Say how strong a job record is: Altered, Signed, Pinned or Unreadable.
    Verify {
        file: PathBuf,
        /// Cloak's built `manifest.json`; a record is Pinned only when every piece it ran on matches its pins.
        #[arg(long)] manifest: Option<PathBuf>,
        #[arg(long)] json: bool,
    },
    /// Show this computer's record key, to compare with the key a record names.
    Key { #[arg(long)] data_dir: Option<PathBuf>, #[arg(long)] json: bool },
}

#[derive(Debug, Args)]
struct VerifyReleaseArgs {
    #[arg(long)] installer: PathBuf,
    #[arg(long)] feed: Option<PathBuf>,
    #[arg(long)] platform: Option<String>,
    #[arg(long)] expected_sha256: Option<String>,
    #[arg(long)] pubkey: Option<String>,
    #[arg(long)] json: bool,
}

#[derive(Debug, Subcommand)]
enum ServiceAction {
    Install { #[arg(long, default_value_t = DEFAULT_DOOR_PORT)] port: u16, #[arg(long)] local_url: Option<String>, #[arg(long)] no_enable: bool, #[arg(long)] json: bool },
    Status { #[arg(long)] json: bool },
    Uninstall { #[arg(long)] no_disable: bool, #[arg(long)] json: bool },
}

#[derive(Debug, Subcommand)]
enum ProfileAction {
    List { #[arg(long)] json: bool },
    Add { #[arg(long)] category: String, text: String, #[arg(long)] json: bool },
    Approve { id: String, #[arg(long)] json: bool },
    Delete { id: String, #[arg(long)] json: bool },
    Import { path: PathBuf, #[arg(long)] json: bool },
    Export { #[arg(long)] json: bool },
}

#[derive(Debug, Subcommand)]
enum InboxAction {
    List { #[arg(long)] json: bool },
    Capture { #[arg(long)] title: Option<String>, body: String, #[arg(long)] json: bool },
    ImportFile { path: PathBuf, #[arg(long)] json: bool },
    TriageProfile { id: String, #[arg(long, default_value = "what_ive_learned")] category: String, #[arg(long)] json: bool },
    Delete { id: String, #[arg(long)] json: bool },
}

#[derive(Debug, Subcommand)]
enum PermissionsAction {
    List { #[arg(long)] json: bool },
    Grant {
        #[arg(long)] app_id: String,
        #[arg(long)] app_name: String,
        #[arg(long)] scope: String,
        #[arg(long, default_value = "one_hour")] duration: String,
        #[arg(long)] output_folder: Option<String>,
        #[arg(long)] budget_usd: Option<String>,
        #[arg(long)] json: bool,
    },
    Revoke { grant_id: String, #[arg(long)] json: bool },
    Audit { #[arg(long)] json: bool },
}

#[derive(Debug, Subcommand)]
enum DemoAction { Firewall { #[arg(long)] json: bool } }

#[derive(Debug, Subcommand)]
enum TaskmarketAction {
    Snapshot { #[arg(long)] json: bool },
    Browse { #[arg(long)] status: Option<String>, #[arg(long)] mode: Option<String>, #[arg(long)] tags: Option<String>, #[arg(long)] q: Option<String>, #[arg(long)] limit: Option<u32>, #[arg(long)] chain_id: Option<u64>, #[arg(long)] json: bool },
    Inspect { task_id: String, #[arg(long)] json: bool },
    Workspace { task_id: String, #[arg(long)] brief_file: Option<PathBuf>, #[arg(long)] json: bool },
    Stage { #[arg(long)] task_id: String, #[arg(long)] file: PathBuf, #[arg(long)] name: Option<String>, #[arg(long, default_value = "application/octet-stream")] mime: String, #[arg(long, default_value = "final")] role: String, #[arg(long)] checks_json: Option<String>, #[arg(long)] json: bool },
    Propose { #[arg(long)] kind: String, #[arg(long)] task_id: Option<String>, #[arg(long)] worker_address: Option<String>, #[arg(long)] submission_id: Option<String>, #[arg(long)] artifact_id: Option<String>, #[arg(long, default_value = "{}")] body_json: String, #[arg(long, default_value_t = 0)] escrow_micro_usd: u64, #[arg(long, default_value_t = 0)] fee_ceiling_micro_usd: u64, #[arg(long)] json: bool },
    Retry { op_id: String, #[arg(long)] json: bool },
    Cancel { op_id: String, #[arg(long)] json: bool },
    ActionQueue { #[arg(long, default_value_t = 20)] limit: u32, #[arg(long)] json: bool },
    Events { #[arg(long = "task-id")] task_ids: Vec<String>, #[arg(long)] json: bool },
    Recommend { #[arg(long)] task_id: Option<String>, #[arg(long)] category: Option<String>, #[arg(long)] tags: Vec<String>, #[arg(long)] description: Option<String>, #[arg(long)] ram_gib: Option<u64>, #[arg(long)] json: bool },
    Playbook { #[arg(long)] category: Option<String>, #[arg(long)] tags: Vec<String>, #[arg(long, default_value_t = 5)] limit: usize, #[arg(long)] json: bool },
    ExportLora { output: PathBuf, #[arg(long)] json: bool },
    Wallet { #[command(subcommand)] action: TaskmarketWalletAction },
    Submissions { task_id: String, #[arg(long)] manifest: Option<String>, #[arg(long)] json: bool },
    OpStatus { op_id: String, #[arg(long)] json: bool },
    LegalStatus { #[arg(long)] json: bool },
    AgentConfig { #[arg(long, default_value_t = DEFAULT_DOOR_PORT)] port: u16, #[arg(long)] json: bool },
}

#[derive(Debug, Subcommand)]
enum TaskmarketWalletAction {
    Status { #[arg(long)] json: bool },
    Create { #[arg(long)] json: bool },
}

#[derive(Debug)]
struct CliErr(ExitCode, String);
impl CliErr {
    fn fail(msg: impl Into<String>) -> Self { Self(ExitCode::FAILURE, msg.into()) }
    fn invalid(msg: impl Into<String>) -> Self { Self(ExitCode::from(2), msg.into()) }
}
impl From<String> for CliErr { fn from(msg: String) -> Self { Self::fail(msg) } }
type CliRes = Result<ExitCode, CliErr>;

trait ErrCtx<T> {
    fn ctx(self, prefix: &str) -> Result<T, CliErr>;
}
impl<T, E: std::fmt::Display> ErrCtx<T> for Result<T, E> {
    fn ctx(self, prefix: &str) -> Result<T, CliErr> {
        self.map_err(|e| CliErr::fail(format!("{prefix}: {e}")))
    }
}

fn run_cli(f: impl FnOnce() -> CliRes) -> ExitCode {
    match f() {
        Ok(code) => code,
        Err(CliErr(code, msg)) => { eprintln!("{msg}"); code }
    }
}

fn emit_json_or<T: Serialize>(json: bool, value: &T, human: impl FnOnce(&T)) -> ExitCode {
    if json {
        if let Ok(s) = serde_json::to_string_pretty(value) { println!("{s}"); }
    } else {
        human(value);
    }
    ExitCode::SUCCESS
}

fn parse_uuid_arg(raw: &str, kind: &str) -> Result<uuid::Uuid, CliErr> {
    uuid::Uuid::parse_str(raw.trim()).map_err(|_| CliErr::fail(format!("Invalid {kind}UUID '{raw}'.")))
}

fn data_dir(dir: Option<PathBuf>) -> PathBuf { dir.unwrap_or_else(storage::default_data_dir) }

fn read_stdin_bytes(ctx: &str) -> Result<Vec<u8>, CliErr> {
    let mut buf = Vec::new();
    io::stdin().read_to_end(&mut buf).map_err(|e| CliErr::fail(format!("{ctx}: failed reading stdin: {e}")))?;
    Ok(buf)
}

fn write_locked_line(lock: &Mutex<()>, bytes: &[u8]) {
    let _g = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = io::stdout().lock();
    let _ = out.write_all(bytes).and_then(|()| out.write_all(b"\n")).and_then(|()| out.flush());
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Commands::Status(a) => run_control(control::Command::Status, a),
        Commands::Start(a) => run_control(control::Command::Start, a),
        Commands::Pause(a) => run_control(control::Command::Pause, a),
        Commands::Resume(a) => run_control(control::Command::Resume, a),
        Commands::Stop(a) => run_control(control::Command::Stop, a),
        Commands::Verify(a) => run_control(control::Command::Verify, a),
        Commands::Doctor(a) => run_control(control::Command::Doctor, a),
        Commands::Serve(a) => run_cli(|| run_serve(a)),
        Commands::Scrub(a) => run_cli(|| run_scrub(a)),
        Commands::McpProxy(a) => run_cli(|| run_mcp_proxy(a)),
        Commands::McpBridge(a) => run_cli(|| run_mcp_bridge(a)),
        Commands::Agents { action } => run_cli(|| run_agents(action)),
        Commands::Rag { action } => run_cli(|| run_rag(action)),
        Commands::Vault { action } => run_cli(|| run_vault(action)),
        Commands::Models { action } => run_cli(|| run_models(action)),
        Commands::Mesh { action } => run_cli(|| run_mesh(action)),
        Commands::Bridge { action } => run_cli(|| run_bridge(action)),
        Commands::Tor { action } => run_tor(action),
        Commands::Hyperv { action } => run_hyperv(action),
        Commands::Trust { action } => run_trust(action),
        Commands::Posture { config, json } => run_trust_status(config, json),
        Commands::VerifyRelease(a) => run_verify_release(a),
        Commands::Service { action } => run_cli(|| run_service(action)),
        Commands::Quickbar { app_bin, json } => run_cli(|| run_desktop_overlay(app_bin, json, "toggle-quickbar", "--quickbar", "Quick Bar", "cloak quickbar")),
        Commands::Wheel { app_bin, json } => run_cli(|| run_desktop_overlay(app_bin, json, "toggle-wheel", "--wheel", "Command Wheel", "cloak wheel")),
        Commands::Profile { data_dir: d, action } => run_cli(|| run_profile(d, action)),
        Commands::Inbox { data_dir: d, action } => run_cli(|| run_inbox(d, action)),
        Commands::Permissions { data_dir: d, action } => run_cli(|| run_permissions(d, action)),
        Commands::Demo { action } => run_demo(action),
        Commands::Taskmarket { data_dir: d, action } => run_cli(|| run_taskmarket(d, action)),
        Commands::Siwa { data_dir: d, action } => run_cli(|| run_siwa(d, action)),
        Commands::Record { action } => run_cli(|| run_record(action)),
    }
}

const OPEN_LIMIT: Duration = Duration::from_secs(30);

fn run_control(command: control::Command, args: ControlArgs) -> ExitCode {
    let answer = match control::send(command) {
        Err(control::ControlError::NotRunning) if command == control::Command::Start => open_and_send(command),
        answer => answer,
    };
    let (text, failed) = control_output(answer, args.json);
    println!("{text}");
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

fn open_and_send(command: control::Command) -> Result<control::Response, control::ControlError> {
    let app = {
        #[cfg(windows)]
        {
            std::env::current_exe().ok()
                .and_then(|e| Some(e.parent()?.parent()?.join("regents-cloak.exe")))
                .filter(|p| p.is_file())
                .or_else(|| locate_desktop_binary(None))
        }
        #[cfg(not(windows))]
        { locate_desktop_binary(None) }
    }
    .ok_or(control::ControlError::NotRunning)?;
    control::open_app(&app).map_err(|e| control::ControlError::Failed(format!("cannot open {}: {e}", app.display())))?;
    let deadline = Instant::now() + OPEN_LIMIT;
    loop {
        match control::send(command) {
            Err(control::ControlError::NotRunning) if Instant::now() < deadline => thread::sleep(Duration::from_millis(200)),
            Err(control::ControlError::NotRunning) => {
                return Err(control::ControlError::Failed(format!("Cloak did not open within {} seconds", OPEN_LIMIT.as_secs())));
            }
            answer => return answer,
        }
    }
}

fn control_output(answer: Result<control::Response, control::ControlError>, json_mode: bool) -> (String, bool) {
    match answer {
        Ok(resp) => {
            let failed = resp.refusal.is_some() || resp.status.state == control::State::NeedsAttention;
            let text = if json_mode { serde_json::to_string(&resp).unwrap_or_default() } else { control_text(&resp) };
            (text, failed)
        }
        Err(err) => {
            let text = if json_mode {
                let (code, next) = match &err {
                    control::ControlError::NotRunning => ("not_running", control::NextAction::Start),
                    control::ControlError::Refused => ("refused", control::NextAction::None),
                    control::ControlError::Failed(_) => ("failed", control::NextAction::None),
                };
                serde_json::to_string(&json!({ "error": code, "next_action": next, "version": control::VERSION })).unwrap_or_default()
            } else if err == control::ControlError::NotRunning {
                format!("{err}\nRun cloak start to open it.")
            } else {
                err.to_string()
            };
            (text, true)
        }
    }
}

fn control_text(resp: &control::Response) -> String {
    let st = &resp.status;
    let mut lines = Vec::new();
    if let Some(r) = resp.refusal { lines.push(r.title().to_string()); }
    lines.push(st.state.title().to_string());
    if let Some(r) = st.reason {
        lines.push(r.title().to_string());
        lines.push(r.remedy().to_string());
    }
    lines.push(format!("Release: {}", st.release));
    if let Some(c) = &st.check {
        lines.push(format!(
            "Last check: {} at {}",
            if c.passed { "passed" } else { "failed" },
            c.at.with_timezone(&chrono::Local).format("%-I:%M:%S %p")
        ));
    }
    for f in resp.findings.iter().flatten() {
        lines.push(format!("{} {}: {}", if f.passed { "ok    " } else { "failed" }, f.name, f.detail));
    }
    lines.join("\n")
}

fn run_serve(args: ServeArgs) -> CliRes {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().ctx("cloak serve: failed to start async runtime")?;
    let mut cfg = CloakConfig::load_or_default(&CloakConfig::default_path());
    cfg.door_port = args.port;
    if let Some(ref raw) = args.route {
        cfg.default_route = parse_route(raw).ok_or_else(|| {
            CliErr::fail(format!("cloak serve: invalid --route '{raw}' (expected local|near|venice|tempo|zkapi)"))
        })?;
    }
    if let Some(ref raw) = args.profile {
        cfg.set_security_profile(parse_profile(raw).ok_or_else(|| {
            CliErr::fail(format!("cloak serve: invalid --profile '{raw}' (expected localOnly|anonCloud|privateCloud)"))
        })?);
    }
    let local = Arc::new(LoopbackUpstreamAdapter::new(args.local_url.or_else(|| cfg.local_server_url.clone())).ctx("cloak serve")?);
    let upstream: Arc<dyn UpstreamAdapter> = match EncryptedCredentialStore::open_default() {
        Ok(creds) => Arc::new(CompositeUpstreamAdapter::new(local, Arc::new(Mutex::new(creds)), Arc::new(Mutex::new(CloudRouteSettings::from_config(&cfg))))),
        Err(_) => local,
    };
    let data_dir = storage::default_data_dir();
    let state = DoorState::new(cfg, SpendLedger::open_live(Some(data_dir.join("spend-ledger.json")), 200), upstream)
        .with_apps_path(data_dir.join("connected-apps.json"));
    let created = state.create_app("Cloak CLI Session");

    rt.block_on(async move {
        let server = DoorServer::bind(state, args.port).await
            .map_err(|e| CliErr::fail(format!("cloak serve: failed to bind 127.0.0.1:{}: {e}", args.port)))?;
        eprintln!("Cloak Incognito listening strictly on {} (OpenAI: {})", server.base_url(), server.openai_base_url());
        if args.print_key { eprintln!("One-time session API key: {}", created.one_time_api_key); }
        eprintln!("Press Ctrl+C to stop.");
        let _ = tokio::signal::ctrl_c().await;
        eprintln!("\nShutting down Cloak Incognito...");
        server.shutdown().await;
        Ok(ExitCode::SUCCESS)
    })
}

fn run_scrub(args: ScrubArgs) -> CliRes {
    if args.install_hook {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let root = std::iter::successors(Some(cwd.as_path()), |p| p.parent())
            .find(|d| d.join(".git").exists()).map(Path::to_path_buf).unwrap_or(cwd);
        let exe = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_else(|| "cloak".into());
        let res = ScrubEngine::install_git_pre_commit_hook(&root, &exe).ctx("cloak scrub --install-hook")?;
        let status = match (res.already_installed, res.appended_to_existing) {
            (true, _) => "already_installed", (false, true) => "appended", (false, false) => "created",
        };
        return Ok(emit_json_or(args.json, &json!({ "hookPath": res.hook_path.to_string_lossy(), "status": status }), |_| match status {
            "already_installed" => println!("Cloak pre-commit secret check is already installed at {}.", res.hook_path.display()),
            "appended" => println!("Appended Cloak secret check to {}.", res.hook_path.display()),
            _ => println!("Installed Cloak pre-commit hook at {}.", res.hook_path.display()),
        }));
    }
    if args.staged {
        let out = Command::new("git").args(["diff", "--cached", "-U0", "--no-color"]).output().ctx("cloak scrub --staged: failed to invoke git")?;
        if !out.status.success() {
            return Err(CliErr::fail(format!("cloak scrub --staged: git diff failed (exit {:?}). Run inside a Git repository.", out.status.code())));
        }
        return Ok(emit_check_hits(&ScrubEngine::scan_unified_diff(&String::from_utf8_lossy(&out.stdout)), args.json));
    }
    if args.check {
        let mut hits = Vec::new();
        if args.files.is_empty() {
            hits.extend(ScrubEngine::scan_lines(&String::from_utf8_lossy(&read_stdin_bytes("cloak scrub --check")?), "<stdin>"));
        } else {
            for path in &args.files {
                let data = fs::read(path).map_err(|_| CliErr::fail(format!("cloak scrub: cannot read {path}")))?;
                if !data.iter().take(8192).any(|&b| b == 0) {
                    hits.extend(ScrubEngine::scan_lines(&String::from_utf8_lossy(&data), path));
                }
            }
        }
        return Ok(emit_check_hits(&hits, args.json));
    }
    let terms: Vec<String> = args.private_terms.iter().flat_map(|r| PrivacyShieldPolicy::parse_private_terms(r)).collect();
    let input = if args.files.is_empty() {
        String::from_utf8_lossy(&read_stdin_bytes("cloak scrub")?).into_owned()
    } else {
        args.files.iter()
            .map(|p| fs::read(p).map(|d| String::from_utf8_lossy(&d).into_owned()).map_err(|e| CliErr::fail(format!("cloak scrub: cannot read {p}: {e}"))))
            .collect::<Result<Vec<_>, _>>()?.join("\n")
    };
    let result = ScrubEngine::scrub_text(&input, args.mask_entities, &terms);
    Ok(emit_json_or(args.json, &result, |r| { let _ = io::stdout().write_all(r.scrubbed.as_bytes()); }))
}

fn emit_check_hits(hits: &[ScrubSecretHit], json_mode: bool) -> ExitCode {
    let _ = emit_json_or(json_mode, &json!({ "clean": hits.is_empty(), "hitCount": hits.len(), "hits": hits }), |_| {
        if hits.is_empty() {
            println!("Clean: no secrets detected.");
        } else {
            eprintln!("Cloak Privacy Shield blocked {} secret hit{} (raw values omitted):", hits.len(), if hits.len() == 1 { "" } else { "s" });
            for h in hits { eprintln!("  {}:{} — {}", h.file, h.line, h.kinds.join(", ")); }
        }
    });
    if hits.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(2) }
}

fn log_mcp(logger: &Option<Arc<MCPAuditLogger>>, entry: &MCPAuditEntry) {
    if let Some(l) = logger { let _ = l.append(entry); }
}

fn run_mcp_proxy(args: McpProxyArgs) -> CliRes {
    let wrapped = args.command;
    let (executable, child_args) = wrapped.split_first().ok_or_else(|| {
        CliErr::fail("cloak mcp-proxy: pass the wrapped MCP server command after `--`, e.g.:\n  cloak mcp-proxy --read-only -- npx -y @modelcontextprotocol/server-filesystem .")
    })?;
    let server_name = args.server_name.clone().unwrap_or_else(|| {
        Path::new(executable).file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("mcp-server").to_string()
    });
    if args.print_config {
        let mut flags: Vec<String> = [
            (args.read_only, "--read-only"), (args.no_block_secrets, "--no-block-secrets"),
            (args.no_scrub_responses, "--no-scrub-responses"), (args.mask_entities, "--mask-entities"),
        ].into_iter().filter(|&(on, _)| on).map(|(_, f)| f.to_string()).collect();
        for (flag, list) in [("--allow-tools", parse_csv_list(&args.allow_tools)), ("--deny-tools", parse_csv_list(&args.deny_tools)), ("--private-term", args.private_terms.clone())] {
            for val in list { flags.extend([flag.to_string(), val]); }
        }
        if let Some(ref p) = args.audit_log { flags.extend(["--audit-log".into(), p.to_string_lossy().into_owned()]); }
        if args.no_audit_log { flags.push("--no-audit-log".into()); }
        let exe = std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "cloak".into());
        println!("{}", MCPFirewallEngine::config_snippet(&exe, &server_name, &wrapped, &flags));
        return Ok(ExitCode::SUCCESS);
    }

    let policy = MCPFirewallPolicy {
        block_secrets_in_requests: !args.no_block_secrets,
        scrub_secrets_in_responses: !args.no_scrub_responses,
        mask_entities_in_requests: args.mask_entities,
        read_only_mode: args.read_only,
        private_terms: args.private_terms.iter().flat_map(|t| PrivacyShieldPolicy::parse_private_terms(t)).collect(),
        ..Default::default()
    }.with_tool_lists(parse_csv_list(&args.allow_tools), parse_csv_list(&args.deny_tools));

    let max_bytes = policy.max_message_bytes;
    let engine = Arc::new(MCPFirewallEngine::new(policy, &server_name));
    let logger = (!args.no_audit_log).then(|| Arc::new(MCPAuditLogger::new(args.audit_log.unwrap_or_else(MCPAuditLogger::default_log_path))));
    struct ChildGuard(Option<std::process::Child>);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            if let Some(mut c) = self.0.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }

    let mut child = ChildGuard(Some(
        Command::new(executable).args(child_args)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit())
            .spawn().map_err(|e| CliErr::fail(format!("cloak mcp-proxy: failed to launch '{executable}': {e}")))?,
    ));
    let mut child_stdin = child.0.as_mut().unwrap().stdin.take().unwrap();
    let child_stdout = child.0.as_mut().unwrap().stdout.take().unwrap();
    let stdout_lock = Arc::new(Mutex::new(()));
    let child_exited = Arc::new(std::sync::atomic::AtomicBool::new(false));

    let (eng_in, log_in, lock_in, exited_in) = (Arc::clone(&engine), logger.clone(), Arc::clone(&stdout_lock), Arc::clone(&child_exited));
    let t_in = thread::spawn(move || {
        pump_lines(
            BufReader::new(io::stdin()),
            max_bytes,
            |line| {
                if exited_in.load(std::sync::atomic::Ordering::Acquire) { return false; }
                match eng_in.inspect_client_message(line) {
                    MCPFirewallDecision::Forward { payload, audit } => {
                        if let Some(a) = &audit { log_mcp(&log_in, a); }
                        child_stdin.write_all(&payload).and_then(|()| child_stdin.write_all(b"\n")).and_then(|()| child_stdin.flush()).is_ok()
                    }
                    MCPFirewallDecision::BlockWithResponse { response, audit } => {
                        log_mcp(&log_in, &audit);
                        eprintln!("cloak mcp-proxy: blocked {} on {}", audit.verdict, audit.tool_name.as_deref().unwrap_or(&audit.method));
                        write_locked_line(&lock_in, &response);
                        true
                    }
                    MCPFirewallDecision::Drop { audit } => {
                        log_mcp(&log_in, &audit);
                        eprintln!("cloak mcp-proxy: dropped {} on {}", audit.verdict, audit.tool_name.as_deref().unwrap_or(&audit.method));
                        true
                    }
                }
            },
            || {
                if let MCPFirewallDecision::Drop { audit } = eng_in.drop_oversized("request") {
                    log_mcp(&log_in, &audit);
                    eprintln!("cloak mcp-proxy: dropped oversized request (> {max_bytes} bytes)");
                }
                !exited_in.load(std::sync::atomic::Ordering::Acquire)
            },
        );
        drop(child_stdin);
    });

    let (eng_out, log_out, lock_out) = (Arc::clone(&engine), logger, Arc::clone(&stdout_lock));
    let t_out = thread::spawn(move || {
        pump_lines(
            BufReader::new(child_stdout),
            max_bytes,
            |line| {
                match eng_out.inspect_server_message(line) {
                    MCPFirewallDecision::Forward { payload, audit } => {
                        if let Some(a) = &audit {
                            log_mcp(&log_out, a);
                            eprintln!("cloak mcp-proxy: {} ({} redactions)", a.verdict, a.redaction_count);
                        }
                        write_locked_line(&lock_out, &payload);
                    }
                    MCPFirewallDecision::BlockWithResponse { response, audit } => {
                        log_mcp(&log_out, &audit);
                        eprintln!("cloak mcp-proxy: blocked response {}", audit.verdict);
                        write_locked_line(&lock_out, &response);
                    }
                    MCPFirewallDecision::Drop { audit } => log_mcp(&log_out, &audit),
                }
                true
            },
            || {
                if let MCPFirewallDecision::Drop { audit } = eng_out.drop_oversized("response") {
                    log_mcp(&log_out, &audit);
                    eprintln!("cloak mcp-proxy: dropped oversized response (> {max_bytes} bytes)");
                }
                true
            },
        );
    });

    let status = child.0.take().unwrap().wait();
    child_exited.store(true, std::sync::atomic::Ordering::Release);
    // Join stdout reader (closes promptly when child exits); avoid deadlocking on t_in if stdin remains open.
    let _ = t_out.join();
    if t_in.is_finished() {
        let _ = t_in.join();
    }
    Ok(match status {
        Ok(s) if s.success() => ExitCode::SUCCESS,
        Ok(s) => ExitCode::from(s.code().unwrap_or(1).clamp(1, 255) as u8),
        Err(_) => ExitCode::FAILURE,
    })
}

fn run_mcp_bridge(args: McpBridgeArgs) -> CliRes {
    let home = storage::user_home_dir().ok_or_else(|| CliErr::fail("cloak mcp-bridge: could not determine home directory"))?;
    let url = args.url.unwrap_or_else(|| format!("http://127.0.0.1:{}/v1/context/mcp", args.port));
    let token = args.api_key
        .or_else(|| args.api_key_env.as_deref().and_then(|k| std::env::var(k).ok()))
        .or_else(|| std::env::var("CLOAK_API_KEY").ok())
        .or_else(|| args.app.as_deref().and_then(|id| AgentAutoWirer::wired_api_key(id, &home)))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CliErr::fail("cloak mcp-bridge: no Cloak API key found. Wire the agent with `cloak agents wire <tool>` or set CLOAK_API_KEY."))?;
    let task_id = args.task.or_else(|| std::env::var("CLOAK_TASK_ID").ok());
    let grant_id = args.grant.or_else(|| std::env::var("CLOAK_GRANT_ID").ok());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ctx("cloak mcp-bridge: runtime")?;
    let (stdin, stdout) = (io::stdin(), io::stdout());
    pump_lines(stdin.lock(), 5 * 1024 * 1024, |line| {
        let mut out = stdout.lock();
        match rt.block_on(cloak_core::forward_mcp_jsonrpc_http(&url, &token, line, task_id.as_deref(), grant_id.as_deref(), args.allow_remote_url)) {
            Ok(Some(resp)) => { let _ = out.write_all(&resp); if !resp.ends_with(b"\n") { let _ = out.write_all(b"\n"); } let _ = out.flush(); }
            Ok(None) => {}
            Err(msg) => {
                let id = serde_json::from_slice::<serde_json::Value>(line).ok().and_then(|v| v.get("id").cloned()).unwrap_or(serde_json::Value::Null);
                let _ = writeln!(out, "{}", json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": msg}}));
                let _ = out.flush();
            }
        }
        true
    }, || {
        let mut out = stdout.lock();
        let _ = writeln!(out, "{}", json!({"jsonrpc": "2.0", "id": serde_json::Value::Null, "error": {"code": -32600, "message": "MCP JSON-RPC line exceeded 5 MiB limit"}}));
        let _ = out.flush();
        true
    });
    Ok(ExitCode::SUCCESS)
}

fn pump_lines<R: BufRead>(mut reader: R, max_bytes: usize, mut on_line: impl FnMut(&[u8]) -> bool, mut on_oversized: impl FnMut() -> bool) {
    let mut line = Vec::new();
    loop {
        match read_bounded_line(&mut reader, &mut line, max_bytes) {
            BoundedLine::Eof => break,
            BoundedLine::Oversized => {
                if !on_oversized() { break; }
            }
            BoundedLine::Ok => {
                if !line.is_empty() && !on_line(&line) { break; }
            }
        }
    }
}

fn run_agents(action: AgentsAction) -> CliRes {
    let home = storage::user_home_dir().unwrap_or_else(|| PathBuf::from("."));
    match action {
        AgentsAction::Detect { port, json } => {
            let base = format!("http://127.0.0.1:{port}");
            let mut tools = LocalToolDetector::detect_installed(&home, &base, &format!("{base}/v1"), None, true);
            tools.extend(LocalToolDetector::detect_wsl_tools());
            Ok(emit_json_or(json, &tools, |tools| {
                if tools.is_empty() { println!("No supported coding agents detected."); }
                else {
                    for t in tools {
                        println!("{:<14} {:<18} [{}]{}  {}", t.id, t.name, if t.wired { "wired" } else { "unwired" }, if t.wsl { " (WSL2)" } else { "" }, t.path);
                    }
                }
            }))
        }
        AgentsAction::Wire { tool_id, port, api_key, json } => {
            let base = format!("http://127.0.0.1:{port}");
            let tool = DetectedCodingTool {
                id: tool_id.clone(),
                name: LocalToolDetector::spec_by_id(&tool_id).map(|s| s.name.to_string()).unwrap_or_else(|| tool_id.clone()),
                path: tool_id, wired: false, wsl: false,
            };
            let key = api_key.unwrap_or_else(generate_app_api_key);
            register_wired_app_key(&storage::default_data_dir(), &tool.name, &key).ctx("cloak agents wire")?;
            let prime_profile = (tool.id == "prime-agent").then(|| {
                let path = storage::default_config_dir().join("config.json");
                if path.exists() { PrimeModelProfile::from_config(&CloakConfig::load_or_default(&path), None, false) }
                else { PrimeModelProfile::conservative_fallback() }
            });
            let out = AgentAutoWirer::wire_with_options(
                &tool, &base, &format!("{base}/v1"), &key,
                &home, None, cloak_core::TargetShell::current(), prime_profile.as_ref(),
            ).ctx("cloak agents wire")?;
            Ok(emit_json_or(json, &out, |o| {
                println!("Wired {} ({})\n{}", o.tool_name, o.config_path, o.summary);
                if let Some(hint) = &o.launch_hint { println!("Next: {hint}"); }
            }))
        }
        AgentsAction::Unwire { tool_id, json } => {
            let changed = AgentAutoWirer::unwire(&tool_id, &home, None).ctx("cloak agents unwire")?;
            Ok(emit_json_or(json, &json!({ "toolId": tool_id, "unwired": changed }), |_| {
                if changed { println!("Unwired {tool_id} and restored previous configuration."); }
                else { println!("No Cloak wiring found for {tool_id}."); }
            }))
        }
    }
}

fn register_wired_app_key(data_dir: &Path, name: &str, api_key: &str) -> Result<(), String> {
    let path = data_dir.join("connected-apps.json");
    storage::with_file_lock(&path, || -> io::Result<()> {
        let mut apps: Vec<ConnectedAppRecord> = fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if !apps.iter().any(|a| a.matches_key(api_key)) {
            apps.push(ConnectedAppRecord::new(name, api_key));
            let data = serde_json::to_vec_pretty(&apps).map_err(io::Error::other)?;
            storage::write_owner_only_atomically(&path, &data)?;
        }
        Ok(())
    }).map_err(|e| format!("failed updating {}: {e}", path.display()))
}

fn run_rag(action: RagAction) -> CliRes {
    match action {
        RagAction::Index { path, db, json } => {
            let mut idx = LocalFolderRagIndex::open(&db.unwrap_or_else(LocalFolderRagIndex::default_db_path)).ctx("cloak rag index")?;
            let summary = idx.add_and_index_folder(&path).ctx("cloak rag index")?;
            Ok(emit_json_or(json, &summary, |s| {
                println!("Indexed {} ({}) — {} files, {} chunks, {} tags, {} wikilinks.", s.name, s.path, s.file_count, s.chunk_count, s.tag_count, s.wikilink_count);
            }))
        }
        RagAction::Search { query, limit, db, json } => {
            let idx = LocalFolderRagIndex::open(&db.unwrap_or_else(LocalFolderRagIndex::default_db_path)).ctx("cloak rag search")?;
            let hits = idx.search(&query, limit).ctx("cloak rag search")?;
            Ok(emit_json_or(json, &hits, |hits| {
                if hits.is_empty() { println!("No matches."); }
                else {
                    for h in hits {
                        println!("{} ({}) [score {:.2}]", h.relative_path, h.citation, h.score);
                        if let Some(ref title) = h.title { println!("  title: {title}"); }
                        println!("  {}\n", h.snippet.replace('\n', "\n  "));
                    }
                }
            }))
        }
    }
}

fn read_passphrase(env_var: Option<&str>) -> Result<String, String> {
    if let Some(var) = env_var {
        let val = std::env::var(var).map_err(|_| format!("environment variable '{var}' is not set"))?;
        return if val.trim().is_empty() { Err(format!("environment variable '{var}' is empty")) } else { Ok(val) };
    }
    let mut line = String::new();
    io::stdin().read_line(&mut line).map_err(|e| format!("failed reading passphrase from stdin: {e}"))?;
    let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
    if trimmed.trim().is_empty() { Err("passphrase is required via --passphrase-env <ENV_VAR> or stdin".into()) } else { Ok(trimmed) }
}

fn run_vault(action: VaultAction) -> CliRes {
    match action {
        VaultAction::Export { dest, passphrase_env, credentials, json } => {
            let pass = read_passphrase(passphrase_env.as_deref()).ctx("cloak vault export")?;
            let store = match credentials {
                Some(p) => {
                    let dir = p.parent().filter(|d| !d.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(storage::default_data_dir);
                    EncryptedCredentialStore::open(p, SecretStore::new(dir))
                }
                None => EncryptedCredentialStore::open_default(),
            }.ctx("cloak vault export")?;
            let summary = store.export_cloakvault(&pass, &dest).ctx("cloak vault export")?;
            Ok(emit_json_or(json, &summary, |s| println!("{} (sha256: {})", s.summary, s.sha256_prefix)))
        }
        VaultAction::Inspect { file, passphrase_env, json } => {
            let pass = read_passphrase(passphrase_env.as_deref()).ctx("cloak vault inspect")?;
            let summary = EncryptedCredentialStore::inspect_cloakvault(&file, &pass).ctx("cloak vault inspect")?;
            Ok(emit_json_or(json, &summary, |s| {
                println!("Valid .cloakvault v{} (exported {}) — {} wallet{}:", s.version, s.exported_at, s.entries.len(), if s.entries.len() == 1 { "" } else { "s" });
                for e in &s.entries { println!("  - {:?}: {}", e.kind, e.address); }
            }))
        }
    }
}

fn run_models(action: ModelsAction) -> CliRes {
    let mdir = |d: Option<PathBuf>| d.unwrap_or_else(|| default_models_dir(&storage::default_data_dir()));
    match action {
        ModelsAction::List { models_dir, json } => {
            let dir = mdir(models_dir);
            let (models, gpu, llama) = (scan_installed_models(&dir, None).ctx("cloak models list")?, detect_gpu_backend(), locate_llama_server().map(|p| p.to_string_lossy().into_owned()));
            let dir_str = dir.to_string_lossy().into_owned();
            let doc = json!({ "gpuBackend": gpu, "modelsDir": dir_str, "llamaServerAvailable": llama.is_some(), "llamaServerPath": llama, "models": models });
            Ok(emit_json_or(json, &doc, |_| {
                println!("GPU Backend:  {}\nModels Dir:   {dir_str}\nllama-server: {}", gpu.label(), llama.as_deref().unwrap_or("not found"));
                for i in &models { println!("  [{}] {} ({:.2} GB{}, {}, {})", i.spec.role_title, i.spec.id, (i.spec.total_bytes as f64) / 1e9, if i.spec.has_mmproj { " + vision" } else { "" }, i.spec.engine, if i.installed { "installed" } else { "not installed" }); }
            }))
        }
        ModelsAction::Pull { model_id, models_dir, config, base_url, json } => {
            let cfg = CloakConfig::load_or_default(&config.unwrap_or_else(CloakConfig::default_path));
            cloak_core::check_provisioning_allowed(cfg.security_profile(), cfg.offline_session_enforced, "Model download").map_err(CliErr::fail)?;
            let (dir, spec) = (mdir(models_dir), find_curated_model(&model_id, None).ctx("cloak models pull")?);
            let base = base_url.unwrap_or_else(|| cloak_core::DEFAULT_HUGGINGFACE_BASE_URL.into());
            let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().ctx("cloak models pull")?;
            let status = rt.block_on(download_model_files_from_base(&dir, &spec, &base, &local_weight_search_roots(&dir), |_| {})).ctx("cloak models pull")?;
            Ok(emit_json_or(json, &status, |s| println!("Pulled {} ({} bytes).", s.spec.id, s.installed_bytes)))
        }
        ModelsAction::Ps { timeout_ms, json } => {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ctx("cloak models ps")?;
            let list = rt.block_on(discover_loopback_servers(Duration::from_millis(timeout_ms.clamp(100, 5000))));
            Ok(emit_json_or(json, &list, |l| if l.is_empty() { println!("No running local model servers."); } else { for s in l { println!("{} ({}): {}", s.kind, s.base_url, s.models.join(", ")); } }))
        }
        ModelsAction::Load { model_id, auto, models_dir, ram_gib, kv_type, parallel, json } => {
            let (dir, spec) = (mdir(models_dir), find_curated_model(&model_id, None).ctx("cloak models load")?);
            let weights = cloak_core::inspect_model_on_disk(&dir, spec.clone()).weights_path.ok_or_else(|| CliErr::fail(format!("'{model_id}' is not installed")))?;
            let gguf = parse_gguf_header_path(&weights).ok();
            let ram = ram_gib.or_else(detect_system_memory_gib).unwrap_or(16) * (1024 * 1024 * 1024);
            let ctx = if auto { gguf.as_ref().map(|m| autofit_context_tokens(m, ram.saturating_sub(spec.total_bytes).max(512 << 20), &kv_type, parallel)).unwrap_or(spec.context_tokens) } else { spec.context_tokens };
            let ot = gguf.as_ref().and_then(|m| moe_offload_override_arg(m, ram * 3 / 4, spec.total_bytes, None));
            let doc = json!({ "modelId": spec.id, "weightsPath": weights, "autoFit": auto, "ctxSize": ctx, "kvType": kv_type, "parallel": parallel, "moeTensorOverride": ot, "capabilities": gguf.as_ref().map(|m| &m.capabilities) });
            Ok(emit_json_or(json, &doc, |_| println!("Load plan {}: ctx={ctx} kv={kv_type} parallel={parallel} ot={ot:?}", spec.id)))
        }
        ModelsAction::Unload { json } => {
            let msg = "cloak models unload: no managed llama-server runtime is attached to this one-shot CLI process; stop `cloak serve` or unload via the desktop app.";
            if json {
                let _ = emit_json_or(true, &json!({ "unloaded": false, "error": msg }), |_| {});
                Ok(ExitCode::FAILURE)
            } else {
                Err(CliErr::fail(msg))
            }
        }
        ModelsAction::Rm { model_id, models_dir, json } => {
            let out = delete_model_preserving_shared_sidecars(&mdir(models_dir), &model_id, &load_curated_catalog(None).ctx("cloak models rm")?).ctx("cloak models rm")?;
            Ok(emit_json_or(json, &out, |o| println!("Removed {} file(s), preserved {} shared sidecar(s).", o.removed_files.len(), o.preserved_sidecars.len())))
        }
        ModelsAction::Update { models_dir, config, base_url, json } => {
            let cfg = CloakConfig::load_or_default(&config.unwrap_or_else(CloakConfig::default_path));
            let inst = scan_installed_models(&mdir(models_dir), None).ctx("cloak models update")?;
            let base = base_url.unwrap_or_else(|| cloak_core::DEFAULT_HUGGINGFACE_BASE_URL.into());
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ctx("cloak models update")?;
            let updates = rt.block_on(check_model_updates(cfg.security_profile(), &inst, &base)).ctx("cloak models update")?;
            Ok(emit_json_or(json, &updates, |l| for u in l.iter().filter(|u| u.update_available) { println!("Update: {} ({}) {} B", u.model_id, u.file_path, u.delta_bytes); }))
        }
        ModelsAction::Inspect { path, json } => {
            let meta = parse_gguf_header_path(&path).ctx("cloak models inspect")?;
            Ok(emit_json_or(json, &meta, |m| println!("GGUF v{} arch={:?} ctx={:?} caps={:?}", m.version, m.architecture, m.context_length, m.capabilities)))
        }
        ModelsAction::Check { path, json } => {
            let trusted = pinned_gguf_fingerprints().ctx("cloak models check")?;
            let check = check_gguf_model(&path, &sha256_file_hex(&path).ctx("cloak models check")?, &trusted).ctx("cloak models check")?;
            Ok(emit_json_or(json, &check, |c| {
                println!("{}\n{}", c.state.label(), c.summary);
                for f in &c.findings {
                    let with = f.paired_with.as_ref().map(|w| format!(" with {w}")).unwrap_or_default();
                    println!("{}: {}{with} in {}: {:.3} (limit {:.3})", f.check.label(), f.token, f.tensor, f.measured, f.limit);
                }
                for ch in &c.checks { if let ScanOutcome::NotRun { reason } = &ch.outcome { println!("Not run: {}: {reason}", ch.id.label()); } }
            }))
        }
        ModelsAction::Overrides { path, json } => {
            let rep = load_user_model_overrides(&path.unwrap_or_else(default_user_overrides_path));
            Ok(emit_json_or(json, &rep, |r| println!("Overrides: {} model(s), {} diagnostic(s)", r.overrides.len(), r.diagnostics.len())))
        }
        ModelsAction::ShareStatus { data_dir, json } => {
            let dir = data_dir.unwrap_or_else(storage::default_data_dir);
            let snap = cloak_model_share::runtime::global_share_runtime().snapshot(&dir).map_err(CliErr::fail)?;
            Ok(emit_json_or(json, &snap, |s| {
                println!(
                    "Model Sharing Posture: {} (enforced={}) · {} {} (disable-upload={}, hybrid-v2={})\nPolicy epoch: {} · Installs: {} · Live transfers: {}",
                    s.posture.sandbox_mode, s.posture.sandbox_enforced, s.capabilities.engine_name, s.capabilities.engine_version,
                    s.capabilities.disable_upload_compiled, s.capabilities.hybrid_v1_v2_interop, s.coordinator.policy_epoch,
                    s.coordinator.installs.len(), s.live_transfers.len()
                );
            }))
        }
        ModelsAction::InspectTorrent { input, json } => {
            let trimmed = input.trim();
            if trimmed.starts_with("magnet:") {
                let mag = cloak_model_share::inspect_magnet_uri(trimmed, &[]).ctx("cloak models inspect-torrent")?;
                Ok(emit_json_or(json, &mag, |m| println!("Magnet infohash_v1={} infohash_v2={:?} badge={:?} trackers={}", m.infohash_v1, m.infohash_v2, m.trust_badge, m.tracker_hints.len())))
            } else {
                let bytes = fs::read(PathBuf::from(trimmed)).ctx("cloak models inspect-torrent")?;
                let tor = cloak_model_share::inspect_local_torrent_bytes(&bytes, &[]).ctx("cloak models inspect-torrent")?;
                Ok(emit_json_or(json, &tor, |t| println!("Torrent '{}' infohash_v1={} hybrid_v2={} files={} bytes={} badge={:?} installPermitted={}", t.name, t.infohash_v1, t.is_hybrid_v2, t.file_count, t.total_bytes_decimal, t.trust_badge, t.install_permitted)))
            }
        }
        ModelsAction::OpenfaceSearch { query, health, mirror, max_gb, safe_only, limit, config, json } => {
            let cfg = CloakConfig::load_or_default(&config.unwrap_or_else(CloakConfig::default_path));
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ctx("cloak models openface-search")?;
            let q = cloak_model_share::openface::OpenFaceBrowseQuery {
                mirror_url: mirror, query, repo_type: Some("model".into()), health,
                sort_by: Some("seeders_desc".into()), limit: Some(limit), offset: None,
                max_size_bytes: max_gb.map(|g| g.saturating_mul(1_000_000_000)), safe_only,
            };
            let res = rt.block_on(cloak_model_share::openface::fetch_openface_browse(&q, cfg.security_profile(), cfg.offline_session_enforced))
                .ctx("cloak models openface-search")?;
            Ok(emit_json_or(json, &res, |r| {
                println!("OpenFace mirror {} ({} verified matches):", r.mirror_url, r.total);
                for it in &r.items {
                    println!("  {:<38} {:>6.2} GB  {:<10} seeders={} witnesses={} seed_ok={} pickle={}",
                        it.repo_id, it.total_size_bytes as f64 / 1e9, it.health, it.seeder_count,
                        it.locally_verified_witnesses, it.seeding_eligible, it.pickle_warning_files.len());
                }
            }))
        }
        ModelsAction::SharePack { source_dir, repo_id, revision, license, data_dir, json } => {
            let dir = data_dir.unwrap_or_else(storage::default_data_dir);
            let inst = cloak_model_share::runtime::global_share_runtime()
                .pack_local_dir_for_sharing(&dir, &source_dir, &repo_id, &revision, &license)
                .map_err(CliErr::fail)?;
            Ok(emit_json_or(json, &inst, |i| println!("Packed & committed install {} ({} files, {} B) ready for opt-in seeding.", i.install_id, i.files.len(), i.total_bytes)))
        }
    }
}

fn run_mesh(action: MeshAction) -> CliRes {
    let open = |r: Option<PathBuf>| MeshPeerRegistry::open(r.unwrap_or_else(MeshPeerRegistry::default_path));
    match action {
        MeshAction::Status { registry, json } => {
            let reg = open(registry);
            let peers = reg.list();
            let doc = json!({ "registryPath": reg.path(), "peerCount": peers.len(), "enabledPeers": peers.iter().filter(|p| p.enabled).count(), "peers": peers });
            Ok(emit_json_or(json, &doc, |_| println!("Cloak Mesh: {} paired peer(s) ({})", peers.len(), reg.path().display())))
        }
        MeshAction::Peers { registry, json } => {
            let peers = open(registry).list();
            Ok(emit_json_or(json, &peers, |l| for p in l { println!("  {} ({}) -> {}", p.id, p.name, p.base_url); }))
        }
        MeshAction::Pair { id, name, url, spki_pin, pubkey, hmac_secret, tailscale_host, registry, json } => {
            let peer = open(registry).pair(MeshPeerConfig { id, name, base_url: url, spki_sha256_pin: spki_pin, ed25519_pubkey_hex: pubkey, hmac_secret_hex: hmac_secret, tailscale_host, enabled: true }).ctx("cloak mesh pair")?;
            Ok(emit_json_or(json, &peer, |p| println!("Paired peer '{}' ({}) at {}.", p.id, p.name, p.base_url)))
        }
        MeshAction::Unpair { id, registry, json } => {
            let removed = open(registry).unpair(&id).ctx("cloak mesh unpair")?;
            Ok(emit_json_or(json, &json!({ "id": id, "unpaired": removed }), |_| println!("Unpair '{id}': {removed}")))
        }
    }
}

fn run_bridge(action: BridgeAction) -> CliRes {
    let BridgeAction::Quote { origin, destination, amount, user, recipient, sender_tcp, json } = action;
    let orig = BridgeAsset::from_id(&origin).ok_or_else(|| CliErr::invalid(format!("cloak bridge quote: unknown origin '{origin}' (expected arcUSDC, baseUSDC, tempoUSDCe, ethereumETH)")))?;
    let dest = BridgeAsset::from_id(&destination).ok_or_else(|| CliErr::invalid(format!("cloak bridge quote: unknown destination '{destination}' (expected arcUSDC, baseUSDC, tempoUSDCe, ethereumETH)")))?;
    if orig == dest { return Err(CliErr::invalid("cloak bridge quote: origin and destination chains must be different")); }
    let atomic = orig.parse_atomic_amount(&amount).ok_or_else(|| CliErr::invalid(format!("cloak bridge quote: invalid amount '{amount}' for {}", orig.short_label())))?;
    let notice = CrossRailBridgePolicy::privacy_notice(orig, dest);
    let circle_note = CrossRailBridgePolicy::circle_alternative_note(orig, dest);
    let sender_path = locate_sender_sidecar();
    let (mut live_quote, mut policy_valid, mut policy_error) = (None, None, None);

    if let Some(u) = user.as_deref() {
        let r = recipient.as_deref().unwrap_or(u);
        if !is_valid_evm_address(u) || !is_valid_evm_address(r) {
            return Err(CliErr::invalid("cloak bridge quote: --user and --recipient must be valid 0x EVM addresses"));
        }
        let client_res = if let Some(tcp) = sender_tcp.as_deref() {
            SenderSidecarClient::connect_tcp(tcp.parse().map_err(|e| CliErr::invalid(format!("cloak bridge quote: invalid --sender-tcp address: {e}")))?)
        } else if let Some(bin) = sender_path.as_deref() {
            SenderSidecarClient::spawn(bin, &storage::default_data_dir())
        } else {
            Err(cloak_door::DoorFailure::invalid("cloak-sender binary not found; provide --sender-tcp or build guest/sender"))
        };
        if let Ok(client) = client_res {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ctx("cloak bridge quote: runtime error")?;
            let q = rt.block_on(client.relay_quote(orig, dest, u, r, &atomic)).map_err(|e| CliErr::fail(format!("cloak bridge quote: {}", e.message)))?;
            let cfg = CloakConfig::load_or_default(&CloakConfig::default_path());
            match CrossRailBridgePolicy::validate(cfg.security_profile(), &SpendPolicy::default(), orig, dest, r, &q) {
                Ok(()) => policy_valid = Some(true),
                Err(v) => { policy_valid = Some(false); policy_error = Some(v.to_string()); }
            }
            live_quote = Some(q);
        }
    }

    let doc = json!({
        "origin": orig, "destination": dest, "amountAtomic": atomic,
        "gaslessOrigin": orig.is_gasless_origin(), "gasSummary": orig.gas_summary(),
        "privacyNotice": notice, "circleNote": circle_note,
        "senderAvailable": sender_path.is_some() || sender_tcp.is_some(),
        "liveQuote": live_quote, "policyValid": policy_valid, "policyError": policy_error,
    });
    Ok(emit_json_or(json, &doc, |_| {
        println!("Route:        {} → {}\nAtomic Input: {atomic}\nGas:          {}\nPrivacy:      {notice}", orig.short_label(), dest.short_label(), orig.gas_summary());
        if let Some(note) = &circle_note { println!("Note:         {note}"); }
        if let Some(q) = &live_quote {
            println!("Live Quote:   {} {} → {} {} (fee ~${:.2}, ETA ~{}s)", q.amount_in_formatted, q.amount_in_symbol, q.amount_out_formatted, q.amount_out_symbol, q.total_fee_usd(), q.time_estimate_seconds);
            println!("Policy:       {}", policy_error.as_ref().map(|e| format!("BLOCKED ({e})")).unwrap_or_else(|| "OK".into()));
        } else {
            println!("Live Quote:   Pass --user 0x... (with cloak-sender available) to fetch live Relay pricing.");
        }
    }))
}

fn run_tor(action: TorAction) -> ExitCode {
    let TorAction::Status { data_dir: d, json } = action;
    let tor_dir = data_dir(d).join("tor").to_string_lossy().into_owned();
    let bin = locate_tor_binary().map(|p| p.to_string_lossy().into_owned());
    let cover = CoverTrafficPolicy::embedded();
    let doc = json!({
        "binaryFound": bin.is_some(), "binaryPath": bin,
        "coverTrafficLockedOnForZkapi": cover.locked_on_for_zkapi(),
        "coverTargetCount": cover.target_count(), "dataDir": tor_dir,
    });
    emit_json_or(json, &doc, |_| {
        println!("Tor Binary:    {}\nCover Traffic: {} ({} targets from reference/cover.json)\nData Dir:      {tor_dir}",
            bin.as_deref().unwrap_or("not found"),
            if cover.locked_on_for_zkapi() { "LOCKED ON for zkAPI" } else { "unlocked" },
            cover.target_count());
    })
}

fn run_hyperv(action: HypervAction) -> ExitCode {
    let HypervAction::Check { data_dir: d, json } = action;
    emit_json_or(json, &check_hyperv_preflight(&data_dir(d)), |r| {
        println!("Platform:      {:?} ({})\nReady to Boot: {}\nHCS API:       {}\nVM Platform:   {}\nGuest Kernel:  {}\nGuest Initrd:  {}\nPayment Disk:  {}\nTor Binary:    {}\nSummary:       {}",
            r.platform, r.os_version, r.ready_to_boot, r.computecore_available, r.vm_platform_enabled,
            r.kernel_image_present, r.initrd_present, r.payment_disk_present, r.tor_binary_present, r.summary);
        for cmd in &r.remediation_commands { println!("  Remediation: {cmd}"); }
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TrustVerifyCliDocument { path: String, cryptographically_signed: bool, integrity_note: &'static str, #[serde(flatten)] check: ReceiptBundleCheck }

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct VerifyReleaseCliDocument {
    installer_path: String, feed_path: Option<String>, feed_version: Option<String>, platform_key: Option<String>,
    actual_sha256: Option<String>, expected_sha256: Option<String>, sha256_matches: bool,
    feed_signature_present: Option<bool>, signature_verified: Option<bool>, authenticity_note: Option<String>,
    verified: bool, error: Option<String>,
}

fn run_trust_status(config: Option<PathBuf>, json: bool) -> ExitCode {
    let cfg_path = config.unwrap_or_else(CloakConfig::default_path);
    let dir = cfg_path.parent().map(Path::to_path_buf).unwrap_or_else(storage::default_data_dir);
    let cfg = CloakConfig::load_or_default(&cfg_path);
    let profile = cfg.security_profile();
    let exe = std::env::current_exe().ok();
    let exe_sha = exe.as_deref().and_then(|p| sha256_file_hex(p).ok());
    let exe_path = exe.map(|p| p.to_string_lossy().into_owned());
    let tor_found = locate_tor_binary().is_some();
    let (acct_conn, acct_susp, acct_summary) = RegentsAccountManager::new(&dir, SecretStore::new(&dir))
        .and_then(|m| m.status(profile))
        .map(|s| (s.connected, s.suspended_by_profile, regents_account_trust_line(&s)))
        .unwrap_or_else(|_| (false, false, "Not linked (Cloak needs no Regents account)".into()));
    let catalog = formal_verification_catalog();
    let firewall = FirewallLevel::detect(&cfg.firewall_snapshot).title().to_string();
    let sandbox = worker_sandbox_posture_summary();
    let platform = PlatformKind::current();
    let doc = json!({
        "version": env!("CARGO_PKG_VERSION"), "platform": platform,
        "executablePath": exe_path, "executableSha256": exe_sha,
        "securityProfile": profile, "securityProfileTitle": profile.title(),
        "firewallLevel": firewall, "workerSandboxPosture": sandbox,
        "torBinaryFound": tor_found, "torSocksAddr": Option::<String>::None,
        "regentsAccountConnected": acct_conn, "regentsAccountSuspended": acct_susp,
        "regentsAccountSummary": acct_summary, "formalVerification": catalog,
    });
    emit_json_or(json, &doc, |_| {
        println!("Cloak CLI:      {}\nPlatform:       {platform:?}\nExecutable:     {}\nBinary SHA-256: {}\nProfile:        {}\nFirewall:       {firewall}\nWorker Sandbox: {sandbox}\nAccount:        {acct_summary}\nTor:            {}\nFormal Proofs:  {} TLA+ models ({} configs) · {} OpenShell Z3 checks ({} unsupported)\nScope Note:     {}",
            env!("CARGO_PKG_VERSION"), exe_path.as_deref().unwrap_or("unknown"), exe_sha.as_deref().unwrap_or("unavailable"),
            profile.title(), if tor_found { "binary installed (not running)" } else { "not installed" },
            catalog.tla_model_count, catalog.tla_config_count, catalog.z3_evaluated_count, catalog.z3_unsupported_count, catalog.scope_disclaimer);
    })
}

fn infer_release_platform_key(installer: &Path) -> Option<&'static str> {
    let lower = installer.file_name()?.to_str()?.to_ascii_lowercase();
    [(".exe", "windows-x86_64-nsis"), (".msi", "windows-x86_64-msi"), (".deb", "linux-x86_64-deb"), (".rpm", "linux-x86_64-rpm"), (".appimage", "linux-x86_64-appimage")]
        .into_iter().find_map(|(ext, key)| lower.ends_with(ext).then_some(key))
}

fn run_verify_release(args: VerifyReleaseArgs) -> ExitCode {
    let mut doc = VerifyReleaseCliDocument {
        installer_path: args.installer.to_string_lossy().into_owned(),
        feed_path: args.feed.as_ref().map(|p| p.to_string_lossy().into_owned()),
        platform_key: args.platform.clone(), expected_sha256: args.expected_sha256.clone(), ..Default::default()
    };
    doc.error = (|| -> Result<(), String> {
        let actual = sha256_file_hex(&args.installer).map(|h| h.to_ascii_lowercase()).map_err(|e| format!("could not hash installer: {e}"))?;
        doc.actual_sha256 = Some(actual.clone());
        let mut feed_sig: Option<String> = None;
        if let Some(feed_path) = &args.feed {
            doc.expected_sha256 = None;
            let raw = fs::read_to_string(feed_path).map_err(|e| format!("could not read release feed: {e}"))?;
            let parsed: serde_json::Value = serde_json::from_str(&raw).map_err(|e| format!("malformed release feed JSON: {e}"))?;
            doc.feed_version = parsed.get("version").and_then(|v| v.as_str()).map(str::to_string);
            let key = args.platform.clone().or_else(|| infer_release_platform_key(&args.installer).map(str::to_string))
                .ok_or("could not infer platform key from installer filename; pass --platform")?;
            doc.platform_key = Some(key.clone());
            let entry = parsed.get("platforms").and_then(|v| v.as_object()).and_then(|m| m.get(&key))
                .ok_or_else(|| format!("platform '{key}' not found in release feed"))?;
            feed_sig = entry.get("signature").and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            doc.feed_signature_present = Some(feed_sig.is_some());
            doc.expected_sha256 = entry.get("sha256").and_then(|v| v.as_str()).map(|s| s.trim().to_ascii_lowercase());
        } else if let Some(exp) = &args.expected_sha256 {
            doc.expected_sha256 = Some(exp.trim().to_ascii_lowercase());
        } else {
            return Err("supply --feed <beta-update.json> (required for cryptographic Ed25519 signature verification)".into());
        }
        let expected = doc.expected_sha256.as_deref()
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_string)
            .ok_or("expected SHA-256 digest is missing or malformed (must be 64 hex chars)")?;
        doc.sha256_matches = constant_time_eq(actual.as_bytes(), expected.as_bytes());
        if !doc.sha256_matches { return Err(format!("SHA-256 mismatch: expected {expected}, got {actual}")); }
        let Some(sig) = feed_sig else {
            doc.signature_verified = Some(false);
            doc.authenticity_note = Some("Unauthenticated SHA-256 digest match only — no Ed25519 release signature verified.".into());
            return Err("no cryptographic Ed25519 release signature verified; pass --feed with a valid Minisign signature".into());
        };
        let bytes = fs::read(&args.installer).map_err(|e| format!("could not read installer for signature verification: {e}"))?;
        let pubkey = args.pubkey.as_deref().unwrap_or(PINNED_TAURI_UPDATER_PUBKEY);
        match verify_minisign_signature(pubkey, &sig, &bytes) {
            Ok(()) => {
                doc.signature_verified = Some(true);
                doc.verified = true;
                doc.authenticity_note = Some("SHA-256 matched and Ed25519 Minisign release signature cryptographically verified.".into());
                Ok(())
            }
            Err(e) => {
                doc.signature_verified = Some(false);
                doc.authenticity_note = Some(format!("Ed25519 Minisign signature check failed: {e}"));
                Err(format!("release signature verification failed: {e}"))
            }
        }
    })().err();

    let _ = emit_json_or(args.json, &doc, |d| if d.verified {
        println!("VERIFIED: {}", d.installer_path);
        if let Some(v) = &d.feed_version { println!("Release:        Cloak {v} ({})", d.platform_key.as_deref().unwrap_or("custom")); }
        if let Some(s) = &d.actual_sha256 { println!("SHA-256:        {s}"); }
        println!("Feed Signature: cryptographically verified (Minisign Ed25519)");
    } else {
        eprintln!("FAILED: {} — {}", d.installer_path, d.error.as_deref().unwrap_or("verification failed"));
    });
    if doc.verified { ExitCode::SUCCESS } else { ExitCode::from(2) }
}

fn run_trust(action: TrustAction) -> ExitCode {
    match action {
        TrustAction::Status { config, json } => run_trust_status(config, json),
        TrustAction::Verify { path, json } => {
            let check = verify_receipt_bundle_file(&path);
            let (intact, signed, note) = (check.is_intact(), check.is_cryptographically_signed(), check.honesty_summary());
            let doc = TrustVerifyCliDocument { path: path.to_string_lossy().into_owned(), cryptographically_signed: signed, integrity_note: note, check };
            let _ = emit_json_or(json, &doc, |d| match &d.check {
                ReceiptBundleCheck::Intact { entry_count, release, security_profile, bundle_sha256, verified_near_signatures, tee_attested_model, usage_totals } => {
                    println!("HASH INTACT (UNKEYED SHA-256 — NOT CRYPTOGRAPHICALLY SIGNED): {}\nRelease:           Cloak {release} ({security_profile})\nReceipts:          {entry_count}\nRecorded NEAR sig: {verified_near_signatures} (recorded at export, not re-verified offline)\nIntegrity Note:    {}", d.path, d.integrity_note);
                    if let Some(m) = tee_attested_model { println!("TEE Attested:      {m}"); }
                    if usage_totals.usage_entry_count > 0 {
                        println!("Usage Metadata:    {} entries (DIEM micro-USD: {}, USD credits micro-USD: {}, ETH gwei: {}, unresolved: {})",
                            usage_totals.usage_entry_count, usage_totals.total_diem_micro_usd, usage_totals.total_usd_credits_micro_usd, usage_totals.total_eth_spent_gwei, usage_totals.unresolved_usage_count);
                    }
                    println!("Bundle SHA-256:    {bundle_sha256}");
                }
                ReceiptBundleCheck::Altered => eprintln!("ALTERED: {} — bundleSHA256 does not match the canonical payload.", d.path),
                ReceiptBundleCheck::Unsupported { schema_version } => eprintln!("UNSUPPORTED: {} — schemaVersion {schema_version} is not supported by this version of cloak.", d.path),
                ReceiptBundleCheck::TooLarge => eprintln!("TOO LARGE: {} exceeds the 25 MiB receipt bundle cap.", d.path),
                ReceiptBundleCheck::Unreadable => eprintln!("UNREADABLE: {} could not be opened or parsed as a Cloak receipt bundle.", d.path),
            });
            if intact { ExitCode::SUCCESS } else { ExitCode::from(2) }
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordVerifyDocument { path: String, strength: &'static str, key_id: Option<String>, sentence: &'static str }

fn run_record(action: RecordAction) -> CliRes {
    match action {
        RecordAction::Verify { file, manifest, json } => {
            let pins = match manifest {
                Some(path) => {
                    let bytes = fs::read(&path).map_err(|e| CliErr::invalid(format!("Couldn't read {}: {e}", path.display())))?;
                    job_record::manifest_pins(&bytes).map_err(|e| CliErr::invalid(format!("{} is not a Cloak manifest: {e}", path.display())))?
                }
                None => BTreeMap::new(),
            };
            let mut bytes = Vec::new();
            fs::File::open(&file)
                .and_then(|f| f.take(job_record::MAX_RECORD_BYTES as u64 + 1).read_to_end(&mut bytes))
                .map_err(|e| CliErr::invalid(format!("Couldn't read {}: {e}", file.display())))?;
            let check = job_record::check(&bytes, &pins);
            let doc = RecordVerifyDocument { path: file.display().to_string(), strength: check.word(), key_id: check.key_id().map(str::to_owned), sentence: check.sentence() };
            emit_json_or(json, &doc, |d| {
                println!("{}", d.strength);
                if let Some(key_id) = &d.key_id { println!("Key  {key_id}"); }
                println!("{}", d.sentence);
            });
            Ok(if matches!(check, RecordCheck::Signed { .. } | RecordCheck::Pinned { .. }) { ExitCode::SUCCESS } else { ExitCode::from(2) })
        }
        RecordAction::Key { data_dir: d, json } => {
            let key_id = job_record::record_key_id(&data_dir(d)).ctx("Couldn't read this computer's record key")?;
            Ok(emit_json_or(json, &json!({ "keyId": key_id }), |_| match &key_id {
                Some(key_id) => println!("{key_id}"),
                None => println!("No record key yet. Cloak makes one when it seals its first job record."),
            }))
        }
    }
}

fn systemd_user_unit_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
        .unwrap_or_else(|| storage::user_home_dir().unwrap_or_else(|| PathBuf::from(".")).join(".config"))
        .join("systemd").join("user").join("cloakd.service")
}

fn quote_systemd_arg(value: &str) -> String { format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")) }

fn render_systemd_unit(cloak_exe: &Path, port: u16, local_url: Option<&str>) -> String {
    let mut exec = format!("{} serve --port {port}", quote_systemd_arg(&cloak_exe.to_string_lossy()));
    if let Some(url) = local_url.map(str::trim).filter(|s| !s.is_empty()) {
        exec.push_str(&format!(" --local-url {}", quote_systemd_arg(url)));
    }
    format!(
        "[Unit]\nDescription=Regents Cloak — Local AI Privacy Gateway (127.0.0.1)\nDocumentation=https://github.com/regents-ai/cloak\nAfter=network.target\n\n\
         [Service]\nType=simple\nExecStart={exec}\nRestart=on-failure\nRestartSec=3\nNoNewPrivileges=yes\nPrivateTmp=yes\nRestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX\nUMask=0077\n\n\
         [Install]\nWantedBy=default.target\n"
    )
}

fn try_systemctl_user(args: &[&str]) -> Option<Result<String, String>> {
    #[cfg(target_os = "linux")]
    {
        let out = Command::new("systemctl").arg("--user").args(args).output().ok()?;
        let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).trim().to_string(), String::from_utf8_lossy(&out.stderr).trim().to_string());
        Some(if out.status.success() { Ok(stdout) } else { Err(if stderr.is_empty() { stdout } else { stderr }) })
    }
    #[cfg(not(target_os = "linux"))]
    { let _ = args; None }
}

fn run_service(action: ServiceAction) -> CliRes {
    let unit_path = systemd_user_unit_path();
    let unit_str = unit_path.to_string_lossy().into_owned();
    match action {
        ServiceAction::Install { port, local_url, no_enable, json } => {
            if let Some(ref url) = local_url && !cloak_door::is_loopback_url(url) {
                return Err(CliErr::invalid(format!("cloak service install: refusing non-loopback --local-url '{url}' (must be 127.0.0.1, localhost, or [::1])")));
            }
            let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("cloak"));
            storage::write_owner_only_atomically(&unit_path, render_systemd_unit(&exe, port, local_url.as_deref()).as_bytes())
                .map_err(|e| CliErr::fail(format!("cloak service install: failed writing {}: {e}", unit_path.display())))?;
            let note = Some(if no_enable {
                "Skipped `systemctl --user enable --now` (--no-enable).".into()
            } else {
                let _ = try_systemctl_user(&["daemon-reload"]);
                match try_systemctl_user(&["enable", "--now", "cloakd.service"]) {
                    Some(Ok(_)) => "Enabled and started cloakd.service via systemd --user.".into(),
                    Some(Err(m)) => format!("Unit written, but `systemctl --user enable --now cloakd.service` did not complete: {m}"),
                    None => "Unit file written (run `systemctl --user daemon-reload && systemctl --user enable --now cloakd.service` on a systemd Linux host).".into(),
                }
            });
            let doc = json!({ "action": "install", "installed": true, "unitPath": unit_str, "activeState": Option::<String>::None, "systemctlNote": note });
            Ok(emit_json_or(json, &doc, |_| {
                println!("Installed systemd user unit: {unit_str}");
                if let Some(ref n) = note { println!("{n}"); }
            }))
        }
        ServiceAction::Status { json } => {
            let active = match try_systemctl_user(&["is-active", "cloakd.service"]) { Some(Ok(s) | Err(s)) if !s.is_empty() => Some(s), _ => None };
            let installed = unit_path.is_file();
            let doc = json!({ "action": "status", "installed": installed, "unitPath": unit_str, "activeState": active, "systemctlNote": Option::<String>::None });
            Ok(emit_json_or(json, &doc, |_| {
                println!("Unit file:    {unit_str} ({})", if installed { "installed" } else { "not installed" });
                if let Some(ref s) = active { println!("systemd user: {s}"); }
            }))
        }
        ServiceAction::Uninstall { no_disable, json } => {
            let note = if no_disable {
                Some("Skipped `systemctl --user disable --now` (--no-disable).".into())
            } else {
                let res = try_systemctl_user(&["disable", "--now", "cloakd.service"]);
                let _ = try_systemctl_user(&["daemon-reload"]);
                match res { Some(Ok(_)) => Some("Stopped and disabled cloakd.service.".into()), Some(Err(m)) => Some(format!("systemctl disable note: {m}")), None => None }
            };
            let removed = if unit_path.exists() {
                fs::remove_file(&unit_path).map_err(|e| CliErr::fail(format!("cloak service uninstall: failed removing {}: {e}", unit_path.display())))?;
                true
            } else { false };
            let note = note.or_else(|| Some(if removed { "Removed cloakd.service." } else { "cloakd.service was not installed." }.into()));
            let doc = json!({ "action": "uninstall", "installed": false, "unitPath": unit_str, "activeState": Option::<String>::None, "systemctlNote": note });
            Ok(emit_json_or(json, &doc, |_| {
                if removed { println!("Removed systemd user unit: {unit_str}"); } else { println!("No systemd user unit found at {unit_str}"); }
            }))
        }
    }
}

fn locate_desktop_binary(explicit: Option<&Path>) -> Option<PathBuf> {
    let bin = if cfg!(windows) { "regents-cloak.exe" } else { "regents-cloak" };
    let mut cands = Vec::new();
    if let Some(p) = explicit { cands.push(p.to_path_buf()); }
    if let Ok(v) = std::env::var("CLOAK_APP_BIN") { cands.push(PathBuf::from(v.trim())); }
    if let Ok(exe) = std::env::current_exe() && let Some(p) = exe.parent() { cands.push(p.join(bin)); }
    #[cfg(target_os = "linux")]
    cands.extend(["/usr/bin/regents-cloak", "/usr/local/bin/regents-cloak"].into_iter().map(PathBuf::from));
    if let Some(pv) = std::env::var_os("PATH") { cands.extend(std::env::split_paths(&pv).map(|d| d.join(bin))); }
    cands.into_iter().find(|p| p.is_file())
}

fn run_desktop_overlay(
    app_bin: Option<PathBuf>,
    json_mode: bool,
    socket_cmd: &str,
    cli_flag: &str,
    label: &str,
    cli_hint: &str,
) -> CliRes {
    #[cfg(not(unix))]
    let _ = (socket_cmd, label);
    let emit = |ok: bool, method: &str, endpoint: Option<String>, summary: String| {
        let _ = emit_json_or(json_mode, &json!({ "triggered": ok, "method": method, "endpoint": endpoint, "summary": summary }), |_| if ok { println!("{summary}"); } else { eprintln!("{summary}"); });
        if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
    };
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let sock = storage::default_runtime_dir().join("quickbar.sock");
        if sock.exists() && let Ok(mut s) = UnixStream::connect(&sock) {
            let _ = (s.set_read_timeout(Some(Duration::from_secs(2))), s.set_write_timeout(Some(Duration::from_secs(2))));
            if s.write_all(format!("{socket_cmd}\n").as_bytes()).is_ok() {
                let _ = (s.flush(), s.read(&mut [0u8; 32]));
                return Ok(emit(true, "unixSocket", Some(sock.to_string_lossy().into_owned()), format!("Signaled running Regents Cloak desktop instance to toggle {label}.")));
            }
        }
    }
    if let Some(bin) = locate_desktop_binary(app_bin.as_deref()) {
        Command::new(&bin).arg(cli_flag).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
            .map_err(|e| CliErr::fail(format!("{cli_hint}: failed invoking {}: {e}", bin.display())))?;
        return Ok(emit(true, "singleInstanceArg", Some(bin.to_string_lossy().into_owned()), format!("Invoked {} {cli_flag} via single-instance IPC.", bin.display())));
    }
    Ok(emit(false, "none", None, format!("No running Regents Cloak desktop instance or regents-cloak binary found. Start Regents Cloak and bind `{cli_hint}` to a compositor shortcut.")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoundedLine {
    Ok,
    Oversized,
    Eof,
}

fn read_bounded_line<R: BufRead>(reader: &mut R, out: &mut Vec<u8>, max_bytes: usize) -> BoundedLine {
    out.clear();
    let mut oversized = false;
    let mut read_any = false;
    loop {
        let buf = match reader.fill_buf() {
            Ok([]) => break,
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return BoundedLine::Eof,
        };
        read_any = true;
        if let Some(nl) = buf.iter().position(|&b| b == b'\n') {
            if !oversized {
                let seg = &buf[..nl];
                if out.len().saturating_add(seg.len()) > max_bytes.saturating_add(1) {
                    oversized = true;
                    out.clear();
                } else {
                    out.extend_from_slice(seg);
                    if out.ends_with(b"\r") { out.pop(); }
                    if out.len() > max_bytes {
                        oversized = true;
                        out.clear();
                    }
                }
            }
            reader.consume(nl + 1);
            return if oversized { BoundedLine::Oversized } else { BoundedLine::Ok };
        }
        let len = buf.len();
        if !oversized {
            if out.len().saturating_add(len) > max_bytes.saturating_add(1) {
                oversized = true;
                out.clear();
            } else {
                out.extend_from_slice(buf);
            }
        }
        reader.consume(len);
    }
    if !read_any {
        return BoundedLine::Eof;
    }
    if out.ends_with(b"\r") { out.pop(); }
    if oversized || out.len() > max_bytes {
        out.clear();
        BoundedLine::Oversized
    } else {
        BoundedLine::Ok
    }
}

fn parse_csv_list(values: &[String]) -> Vec<String> {
    values.iter().flat_map(|v| v.split(',')).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

fn parse_route(raw: &str) -> Option<DoorRoute> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "local" => Some(DoorRoute::Local), "near" => Some(DoorRoute::Near), "venice" => Some(DoorRoute::Venice),
        "tempo" | "boundless" => Some(DoorRoute::Tempo), "zkapi" => Some(DoorRoute::Zkapi), _ => None,
    }
}

fn parse_profile(raw: &str) -> Option<SecurityProfile> {
    match raw.trim() {
        "localOnly" => Some(SecurityProfile::LocalOnly), "anonCloud" => Some(SecurityProfile::AnonCloud),
        "privateCloud" => Some(SecurityProfile::PrivateCloud), _ => None,
    }
}

fn parse_ai_profile_category(raw: &str) -> Option<AiProfileCategory> {
    match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "about_me" | "aboutme" | "about" => Some(AiProfileCategory::AboutMe),
        "how_i_work" | "howiwork" | "work" => Some(AiProfileCategory::HowIWork),
        "my_projects" | "myprojects" | "projects" => Some(AiProfileCategory::MyProjects),
        "what_ive_learned" | "what_i_ve_learned" | "learned" => Some(AiProfileCategory::WhatIveLearned),
        "my_instructions" | "myinstructions" | "instructions" => Some(AiProfileCategory::MyInstructions),
        _ => None,
    }
}

fn parse_permission_duration(raw: &str) -> Option<PermissionDuration> {
    match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "once" => Some(PermissionDuration::Once),
        "one_hour" | "1h" | "hour" => Some(PermissionDuration::OneHour),
        "until_revoked" | "always" => Some(PermissionDuration::UntilRevoked),
        _ => None,
    }
}

fn run_profile(d: Option<PathBuf>, action: ProfileAction) -> CliRes {
    let mut store = AiProfileStore::open(&data_dir(d));
    match action {
        ProfileAction::List { json } => Ok(emit_json_or(json, &store.snapshot(), |s| {
            println!("Portable AI Profile: {} entries ({} categories enabled)", s.entries.len(), s.enabled_categories.len());
            for e in &s.entries { println!("  [{}] ({:?}) {}: {}", e.id, e.status, e.category.title(), e.text); }
        })),
        ProfileAction::Add { category, text, json } => {
            let cat = parse_ai_profile_category(&category).ok_or_else(|| format!("Unknown category '{category}'. Expected about_me, how_i_work, my_projects, what_ive_learned, or my_instructions."))?;
            let entry = store.add_manual_entry(cat, text).ctx("Error")?;
            Ok(emit_json_or(json, &entry, |e| println!("Added approved entry {} ({})", e.id, cat.title())))
        }
        ProfileAction::Approve { id, json } => {
            let entry = store.approve_entry(parse_uuid_arg(&id, "")?).ctx("Error")?;
            Ok(emit_json_or(json, &entry, |e| println!("Approved profile entry {}.", e.id)))
        }
        ProfileAction::Delete { id, json } => {
            let uuid = parse_uuid_arg(&id, "")?;
            store.delete_entry(uuid).ctx("Error")?;
            Ok(emit_json_or(json, &json!({ "deleted": true, "id": uuid }), |_| println!("Deleted profile entry {uuid}.")))
        }
        ProfileAction::Import { path, json } => {
            let raw = fs::read(&path).map_err(|_| format!("Could not read import file: {}", path.display()))?;
            let label = path.file_name().and_then(|n| n.to_str()).unwrap_or("import");
            let staged = store.import_external_bytes(&raw, label).ctx("Import failed")?;
            Ok(emit_json_or(json, &json!({ "stagedCount": staged.len(), "entries": staged }), |_| {
                println!("Staged {} pending candidate(s) into the Portable AI Profile Review Queue.", staged.len());
            }))
        }
        ProfileAction::Export { json } => {
            if json { println!("{}", store.export_json().ctx("Export failed")?); } else { print!("{}", store.export_markdown()); }
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn run_inbox(d: Option<PathBuf>, action: InboxAction) -> CliRes {
    let dir = data_dir(d);
    let mut store = PrivateInboxStore::open(&dir);
    match action {
        InboxAction::List { json } => Ok(emit_json_or(json, &store.list(), |items| {
            println!("Private Inbox: {} item(s)", items.len());
            for i in items { println!("  [{}] ({:?}) {}", i.id, i.status, i.title); }
        })),
        InboxAction::Capture { title, body, json } => {
            let item = store.add_item(title, body, PrivateInboxSource::Note, None).ctx("Capture failed")?;
            Ok(emit_json_or(json, &item, |i| println!("Captured Private Inbox item {} ({}).", i.id, i.title)))
        }
        InboxAction::ImportFile { path, json } => {
            let label = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
            let title = path.file_stem().and_then(|n| n.to_str()).map(ToString::to_string);
            let content = fs::read_to_string(&path).map_err(|_| format!("Could not read text file: {}", path.display()))?;
            let item = store.add_item(title, content, PrivateInboxSource::File, Some(label)).ctx("Refused file import")?;
            Ok(emit_json_or(json, &item, |i| println!("Imported {} into Private Inbox ({}).", path.display(), i.id)))
        }
        InboxAction::TriageProfile { id, category, json } => {
            let uuid = parse_uuid_arg(&id, "")?;
            let cat = parse_ai_profile_category(&category).ok_or_else(|| format!("Unknown category '{category}'."))?;
            let item = store.get(uuid).cloned().ok_or_else(|| format!("Private Inbox item {uuid} not found."))?;
            let entry = AiProfileStore::open(&dir).stage_candidate(cat, item.content, "private_inbox").ctx("Triage failed")?;
            let _ = store.record_promotion(uuid, &format!("AI Profile ({})", cat.title()));
            Ok(emit_json_or(json, &entry, |e| println!("Staged inbox item {uuid} into AI Profile Review Queue ({}).", e.id)))
        }
        InboxAction::Delete { id, json } => {
            let uuid = parse_uuid_arg(&id, "")?;
            store.delete(uuid).ctx("Error")?;
            Ok(emit_json_or(json, &json!({ "deleted": true, "id": uuid }), |_| println!("Deleted Private Inbox item {uuid}.")))
        }
    }
}

fn run_permissions(d: Option<PathBuf>, action: PermissionsAction) -> CliRes {
    let mut center = PermissionCenter::open(&data_dir(d));
    let now = chrono::Utc::now();
    match action {
        PermissionsAction::List { json } => Ok(emit_json_or(json, &center.list_active_grants(now), |grants| {
            println!("Active permission grants: {}", grants.len());
            for g in grants { println!("  [{}] {} -> {} ({:?})", g.id, g.app_name, g.scope.as_str(), g.duration); }
        })),
        PermissionsAction::Grant { app_id, app_name, scope, duration, output_folder, budget_usd, json } => {
            let app_uuid = parse_uuid_arg(&app_id, "app ")?;
            let parsed_scope = ContextPermissionScope::parse(&scope).ok_or_else(|| format!("Unknown permission scope '{scope}'."))?;
            let parsed_duration = parse_permission_duration(&duration).ok_or_else(|| format!("Unknown duration '{duration}'. Expected once, one_hour, or until_revoked."))?;
            let budget_micro = budget_usd.map(|raw| parse_usd_to_micro(&raw).filter(|&v| v > 0).ok_or_else(|| format!("Invalid --budget-usd value '{raw}'."))).transpose()?;
            let grant = center.grant_with_options(app_uuid, app_name, parsed_scope, parsed_duration, Vec::new(), output_folder, budget_micro, now).ctx("Grant refused")?;
            Ok(emit_json_or(json, &grant, |g| println!("Granted {} to {} ({:?}, id={}).", g.scope.as_str(), g.app_name, g.duration, g.id)))
        }
        PermissionsAction::Revoke { grant_id, json } => {
            let uuid = parse_uuid_arg(&grant_id, "grant ")?;
            let revoked = center.revoke(uuid);
            let _ = emit_json_or(json, &json!({ "revoked": revoked, "grantId": uuid }), |_| {
                if revoked { println!("Revoked permission grant {uuid}."); } else { eprintln!("Permission grant {uuid} not found."); }
            });
            Ok(if revoked { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        PermissionsAction::Audit { json } => Ok(emit_json_or(json, &center.list_audit(), |entries| {
            println!("Permission audit log: {} entry(ies)", entries.len());
            for ev in entries.iter().take(30) { println!("  {} [{}] {} {} — {}", ev.timestamp.to_rfc3339(), ev.decision, ev.app_name, ev.scope.as_str(), ev.detail); }
        })),
    }
}

fn run_demo(action: DemoAction) -> ExitCode {
    let DemoAction::Firewall { json } = action;
    let res = run_secret_firewall_demo();
    let _ = emit_json_or(json, &res, |r| println!("{}\nOutbound masked: {}\nRestored locally: {}", r.summary, r.masked_pii_output, r.restored_pii_output));
    if res.secret_blocked && res.pii_roundtrip_exact { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn run_taskmarket(d: Option<PathBuf>, action: TaskmarketAction) -> CliRes {
    let dir = data_dir(d);
    let mut c = TaskmarketController::open(dir.clone()).ctx("cloak taskmarket")?;
    let rt = || tokio::runtime::Builder::new_current_thread().enable_all().build().ctx("cloak taskmarket runtime");
    let emit = |v: serde_json::Value| { println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()); Ok(ExitCode::SUCCESS) };
    fn val<T: Serialize>(t: &T) -> Result<serde_json::Value, CliErr> { serde_json::to_value(t).ctx("serialize") }
    match action {
        TaskmarketAction::Snapshot { .. } => emit(val(&c.snapshot())?),
        TaskmarketAction::Browse { status, mode, tags, q, limit, chain_id, .. } => {
            let f = TaskFilter { chain_id: chain_id.or(Some(c.config.chain_id)), status, mode, limit, tags, q, ..Default::default() };
            let auth = c.resolve_read_auth(None);
            let raw = rt()?.block_on(c.build_adapter(0).ctx("browse")?.list_tasks(&f, auth.as_ref())).ctx("browse")?;
            let tasks = parse_rich_task_list(&raw, chrono::Utc::now());
            emit(json!({ "count": tasks.len(), "tasks": tasks }))
        }
        TaskmarketAction::Inspect { task_id, .. } => {
            let auth = c.resolve_read_auth(None);
            let raw = rt()?.block_on(c.build_adapter(0).ctx("inspect")?.get_task(&task_id, auth.as_ref())).ctx("inspect")?;
            emit(val(&parse_rich_task_detail(&raw, chrono::Utc::now()))?)
        }
        TaskmarketAction::Workspace { task_id, brief_file, .. } => {
            let auth = c.resolve_read_auth(None);
            let raw: serde_json::Value = match brief_file {
                Some(p) => serde_json::from_slice(&fs::read(&p).ctx("read brief")?).ctx("parse brief")?,
                None => rt()?.block_on(c.build_adapter(0).ctx("workspace")?.get_task(&task_id, auth.as_ref())).ctx("workspace")?,
            };
            emit(val(&c.create_isolated_workspace(&parse_rich_task_detail(&raw, chrono::Utc::now())).ctx("workspace")?)?)
        }
        TaskmarketAction::Stage { task_id, file, name, mime, role, checks_json, .. } => {
            let fname = name.or_else(|| file.file_name().and_then(|n| n.to_str()).map(str::to_string)).unwrap_or_else(|| "artifact.bin".into());
            let checks: Vec<TaskCheckSpec> = match checks_json { Some(s) => serde_json::from_str(&s).ctx("checks-json")?, None => Vec::new() };
            emit(val(&c.stage_artifact(&task_id, &file, &fname, &mime, &role, &checks).ctx("stage")?)?)
        }
        TaskmarketAction::Propose { kind, task_id, worker_address, submission_id, artifact_id, body_json, escrow_micro_usd, fee_ceiling_micro_usd, .. } => {
            let k: OpKind = serde_json::from_value(json!(kind)).map_err(|_| CliErr::invalid(format!("invalid --kind '{kind}'")))?;
            let body: serde_json::Value = serde_json::from_str(&body_json).ctx("body-json")?;
            emit(val(&c.prepare_op(PrepareOpRequest { kind: k, task_id, worker_address, submission_id, artifact_id, artifact_ids: Vec::new(), body, escrow_micro_usd, fee_ceiling_micro_usd }).ctx("propose")?)?)
        }
        TaskmarketAction::Retry { op_id, .. } => {
            let id = parse_uuid_arg(&op_id, "op ")?;
            let adp = c.build_adapter(c.journal.get(id).map(|o| o.approved_max_micro_usd).unwrap_or(0)).ctx("retry")?;
            emit(val(&rt()?.block_on(c.resume_operation(id, adp.as_ref(), None)).ctx("retry")?)?)
        }
        TaskmarketAction::Cancel { op_id, .. } => {
            let id = parse_uuid_arg(&op_id, "op ")?;
            emit(val(&c.cancel_op(id).ctx("cancel")?)?)
        }
        TaskmarketAction::ActionQueue { limit, .. } => {
            let adp = c.build_adapter(0).ctx("action-queue")?;
            emit(rt()?.block_on(c.get_action_queue(adp.as_ref(), limit, None, None)).ctx("action-queue")?)
        }
        TaskmarketAction::Events { task_ids, .. } => {
            let adp = c.build_adapter(0).ctx("events")?;
            let added = rt()?.block_on(c.poll_events(adp.as_ref(), &task_ids, None)).ctx("events")?;
            emit(json!({ "added": added, "totalEvents": c.event_feed.events.len() }))
        }
        TaskmarketAction::Recommend { task_id, category, tags, description, ram_gib, .. } => {
            let auth = c.resolve_read_auth(None);
            let raw = match task_id {
                Some(tid) => rt()?.block_on(c.build_adapter(0).ctx("recommend")?.get_task(&tid, auth.as_ref())).ctx("recommend")?,
                None => json!({ "id": "local-query", "category": category, "tags": parse_csv_list(&tags), "description": description.unwrap_or_default() }),
            };
            let installed: Vec<String> = scan_installed_models(&default_models_dir(&dir), None).unwrap_or_default().into_iter().filter(|m| m.installed).map(|m| m.spec.id).collect();
            emit(val(&recommend_model_for_task(&parse_rich_task_detail(&raw, chrono::Utc::now()), ram_gib.or_else(detect_system_memory_gib).unwrap_or(16), &installed))?)
        }
        TaskmarketAction::Playbook { category, tags, limit, .. } => emit(json!({
            "playbookCount": c.playbook.len(), "leaderboard": c.model_leaderboard(),
            "matches": category.as_deref().map(|cat| c.match_playbook_examples(cat, &parse_csv_list(&tags), limit)), "entries": c.playbook
        })),
        TaskmarketAction::ExportLora { output, .. } => emit(json!({ "outputPath": output, "exportedCount": c.export_lora_training_jsonl(&output).ctx("export-lora")? })),
        TaskmarketAction::Wallet { action } => match action {
            TaskmarketWalletAction::Status { .. } => emit(val(&c.wallet_status())?),
            TaskmarketWalletAction::Create { .. } => emit(val(&c.create_dedicated_wallet().ctx("wallet create")?)?),
        },
        TaskmarketAction::Submissions { task_id, manifest, .. } => {
            let out = match manifest {
                Some(sid) => rt()?.block_on(c.inspect_submission_manifest(&task_id, &sid, None)).ctx("manifest")?,
                None => rt()?.block_on(c.list_submissions_and_verify(&task_id, None)).ctx("submissions")?,
            };
            emit(out)
        }
        TaskmarketAction::OpStatus { op_id, .. } => {
            let id = parse_uuid_arg(&op_id, "op ")?;
            let op = c.journal.get(id).cloned().ok_or_else(|| CliErr::fail(format!("Operation {id} not found")))?;
            emit(val(&op)?)
        }
        TaskmarketAction::LegalStatus { .. } => {
            let adp = c.build_adapter(0).ctx("legal-status")?;
            emit(val(&rt()?.block_on(c.get_legal_status(adp.as_ref())).ctx("legal-status")?)?)
        }
        TaskmarketAction::AgentConfig { port, .. } => emit(cloak_core::taskmarket_agent_config_snippet(port)),
    }
}

#[derive(Debug, Subcommand)]
enum SiwaAction {
    /// Create a dedicated local SIWA secp256k1 identity sealed in Cloak (works offline).
    Create {
        name: String,
        #[arg(long, default_value_t = cloak_core::DEFAULT_SIWA_CHAIN_ID)]
        chain_id: u64,
        #[arg(long)]
        json: bool,
    },
    /// List Cloak-managed SIWA agent identities and custody labels.
    List { #[arg(long)] json: bool },
    /// Pause local signing for an agent identity on this device.
    Pause { agent_id: String, #[arg(long)] json: bool },
    /// Resume local signing for a paused agent identity.
    Resume { agent_id: String, #[arg(long)] json: bool },
    /// Permanently revoke a local SIWA agent identity and erase its sealed key.
    Revoke { agent_id: String, #[arg(long)] json: bool },
    /// Pair a Cloak SIWA agent with your Regents account using a one-time pairing code (All modes only).
    Pair {
        agent_id: String,
        #[arg(long)]
        code: String,
        #[arg(long, default_value = "privateCloud")]
        profile: String,
        #[arg(long, default_value = cloak_core::DEFAULT_SIWA_BROKER_URL)]
        broker_url: String,
        #[arg(long, default_value = cloak_core::DEFAULT_REGENTS_SERVICE_URL)]
        regents_url: String,
        #[arg(long)]
        json: bool,
    },
    /// Issue a scoped Cloak action grant restricting an agent caller to typed Regents actions.
    Grant {
        agent_id: String,
        /// Comma-separated typed actions (e.g. regents_check_in,regents_list_assignments).
        #[arg(long)]
        actions: String,
        #[arg(long)]
        caller_app: Option<String>,
        #[arg(long, default_value_t = 25)]
        max_calls: u32,
        #[arg(long, default_value_t = 60)]
        ttl_minutes: u64,
        #[arg(long)]
        task: Option<String>,
        #[arg(long, default_value = cloak_core::DEFAULT_REGENTS_SERVICE_URL)]
        origin: String,
        #[arg(long)]
        json: bool,
    },
    /// Execute a typed SIWA service action enforced by a Cloak grant (refuses operations outside the grant).
    Exec {
        agent_id: String,
        #[arg(long)]
        grant: String,
        #[arg(long)]
        action: String,
        #[arg(long)]
        caller_app: Option<String>,
        #[arg(long)]
        body_json: Option<String>,
        #[arg(long, default_value = "privateCloud")]
        profile: String,
        #[arg(long, default_value = cloak_core::DEFAULT_SIWA_BROKER_URL)]
        broker_url: String,
        #[arg(long, default_value = cloak_core::DEFAULT_REGENTS_SERVICE_URL)]
        regents_url: String,
        #[arg(long)]
        json: bool,
    },
    /// Read secret-free SIWA signing & refusal audit entries.
    Audit {
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
}

fn parse_grant_caller(caller_app: Option<String>) -> Result<GrantCaller, CliErr> {
    match caller_app {
        Some(raw) => Ok(GrantCaller::App(parse_uuid_arg(&raw, "caller-app ")?)),
        None => Ok(GrantCaller::NativeChat),
    }
}

fn run_siwa(dir: Option<PathBuf>, action: SiwaAction) -> CliRes {
    let base = data_dir(dir);
    let rt = || tokio::runtime::Builder::new_current_thread().enable_all().build().ctx("cloak siwa runtime");
    let mgr_for = |broker_url: String, regents_url: String| {
        SiwaIdentityManager::open(
            &base,
            SiwaEndpointConfig { broker_url, regents_url, allow_loopback_http: false },
        )
    };
    let default_mgr = || SiwaIdentityManager::open(&base, SiwaEndpointConfig::default());

    match action {
        SiwaAction::Create { name, chain_id, json } => {
            let rec = default_mgr().create_identity(name, Some(chain_id)).ctx("cloak siwa create")?;
            Ok(emit_json_or(json, &rec, |r| {
                println!("Created SIWA identity {} ({})", r.name, r.agent_id);
                println!("  Subject: {}", r.subject);
                println!("  Custody: {}", r.custody_label);
            }))
        }
        SiwaAction::List { json } => {
            let list = default_mgr().list_identities().ctx("cloak siwa list")?;
            Ok(emit_json_or(json, &list, |items| {
                if items.is_empty() {
                    println!("No Cloak SIWA agent identities created yet.");
                }
                for a in items {
                    println!("{}  {}  [{:?}]  {}", a.agent_id, a.subject, a.status, a.name);
                    println!("  Custody: {}", a.custody_label);
                }
            }))
        }
        SiwaAction::Pause { agent_id, json } => {
            let id = parse_uuid_arg(&agent_id, "agent ")?;
            let rec = default_mgr().pause_identity(id).ctx("cloak siwa pause")?;
            Ok(emit_json_or(json, &rec, |r| println!("Paused local SIWA signing for {} ({})", r.name, r.agent_id)))
        }
        SiwaAction::Resume { agent_id, json } => {
            let id = parse_uuid_arg(&agent_id, "agent ")?;
            let rec = default_mgr().resume_identity(id).ctx("cloak siwa resume")?;
            Ok(emit_json_or(json, &rec, |r| println!("Resumed local SIWA signing for {} ({})", r.name, r.agent_id)))
        }
        SiwaAction::Revoke { agent_id, json } => {
            let id = parse_uuid_arg(&agent_id, "agent ")?;
            let rec = default_mgr().revoke_identity(id).ctx("cloak siwa revoke")?;
            Ok(emit_json_or(json, &rec, |r| println!("Revoked SIWA identity {} ({}) and erased local key", r.name, r.agent_id)))
        }
        SiwaAction::Pair { agent_id, code, profile, broker_url, regents_url, json } => {
            let id = parse_uuid_arg(&agent_id, "agent ")?;
            let prof = parse_profile(&profile).ok_or_else(|| CliErr::fail(format!("Invalid --profile '{profile}'")))?;
            let mgr = mgr_for(broker_url, regents_url);
            let rec = rt()?.block_on(mgr.pair_with_regents(id, &code, prof)).ctx("cloak siwa pair")?;
            Ok(emit_json_or(json, &rec, |r| println!("Paired {} ({}) with Regents account", r.name, r.subject)))
        }
        SiwaAction::Grant { agent_id, actions, caller_app, max_calls, ttl_minutes, task, origin, json } => {
            let id = parse_uuid_arg(&agent_id, "agent ")?;
            let caller = parse_grant_caller(caller_app)?;
            let mut parsed = Vec::new();
            for part in actions.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let act = SiwaServiceAction::parse(part)
                    .ok_or_else(|| CliErr::fail(format!("Unknown typed SIWA action '{part}'")))?;
                parsed.push(act);
            }
            let grant = default_mgr()
                .create_action_grant(id, caller, cloak_core::DEFAULT_SIWA_AUDIENCE, vec![origin], parsed, max_calls, Some(ttl_minutes), task)
                .ctx("cloak siwa grant")?;
            Ok(emit_json_or(json, &grant, |g| {
                println!("Issued SIWA action grant {} (max_calls={}, actions={:?})", g.grant_id, g.max_calls, g.allowed_actions);
            }))
        }
        SiwaAction::Exec { agent_id, grant, action, caller_app, body_json, profile, broker_url, regents_url, json } => {
            let aid = parse_uuid_arg(&agent_id, "agent ")?;
            let gid = parse_uuid_arg(&grant, "grant ")?;
            let caller = parse_grant_caller(caller_app)?;
            let act = SiwaServiceAction::parse(&action)
                .ok_or_else(|| CliErr::fail(format!("Unknown typed SIWA action '{action}'")))?;
            let prof = parse_profile(&profile).ok_or_else(|| CliErr::fail(format!("Invalid --profile '{profile}'")))?;
            let body: Option<serde_json::Value> = match body_json {
                Some(raw) => Some(serde_json::from_str(&raw).map_err(|e| CliErr::fail(format!("Invalid --body-json: {e}")))?),
                None => None,
            };
            let mgr = mgr_for(broker_url, regents_url);
            let res = rt()?
                .block_on(mgr.execute_typed_action(aid, gid, caller, act, body.as_ref(), prof))
                .ctx("cloak siwa exec")?;
            Ok(emit_json_or(json, &res, |r| {
                println!("Executed {} ({} {}) -> HTTP {} (remaining calls: {})", r.action.as_str(), r.method, r.url, r.http_status, r.remaining_calls);
            }))
        }
        SiwaAction::Audit { limit, json } => {
            let entries = default_mgr().read_audit_log(limit).ctx("cloak siwa audit")?;
            Ok(emit_json_or(json, &entries, |items| {
                if items.is_empty() {
                    println!("No SIWA audit entries recorded yet.");
                }
                for e in items {
                    println!("[{}] {}  {}  decision={}  {}", e.recorded_at.to_rfc3339(), e.action, e.subject, e.decision, e.summary);
                }
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_all_subcommands() {
        let cli = Cli::try_parse_from([
            "cloak", "mcp-proxy", "--read-only", "--allow-tools", "read_file", "--deny-tools", "exec",
            "--mask-entities", "--print-config", "--", "npx", "-y", "@modelcontextprotocol/server-filesystem", ".",
        ]).unwrap();
        match cli.command {
            Commands::McpProxy(a) => assert!(a.read_only && a.mask_entities && a.print_config && a.command[0] == "npx"),
            _ => panic!("Expected McpProxy"),
        }
        let cases: &[&[&str]] = &[
            &["cloak", "status", "--json"], &["cloak", "serve", "--port", "8742"],
            &["cloak", "scrub", "--check", "--staged", "--mask-entities", "--json"],
            &["cloak", "agents", "detect", "--json"], &["cloak", "agents", "wire", "claude-code"],
            &["cloak", "agents", "unwire", "claude-code"], &["cloak", "rag", "index", "/tmp/notes", "--json"],
            &["cloak", "rag", "search", "firewall", "--limit", "5", "--json"],
            &["cloak", "vault", "export", "backup.cloakvault", "--passphrase-env", "CLOAK_VAULT_PASS", "--json"],
            &["cloak", "vault", "inspect", "backup.cloakvault", "--passphrase-env", "CLOAK_VAULT_PASS", "--json"],
            &["cloak", "models", "list", "--json"],
            &["cloak", "bridge", "quote", "--origin", "arcUSDC", "--destination", "tempoUSDCe", "--amount", "5", "--json"],
            &["cloak", "tor", "status", "--json"], &["cloak", "hyperv", "check", "--json"],
            &["cloak", "trust", "status", "--json"], &["cloak", "trust", "verify", "bundle.json", "--json"],
            &["cloak", "service", "install", "--port", "8742", "--no-enable", "--json"],
            &["cloak", "service", "status", "--json"], &["cloak", "service", "uninstall", "--no-disable", "--json"],
            &["cloak", "quickbar", "--json"], &["cloak", "wheel", "--json"], &["cloak", "profile", "list", "--json"],
            &["cloak", "profile", "add", "--category", "how_i_work", "Prefer concise Rust", "--json"],
            &["cloak", "inbox", "list", "--json"],
            &["cloak", "inbox", "capture", "--title", "Lease", "60-day notice window", "--json"],
            &["cloak", "permissions", "list", "--json"],
            &["cloak", "permissions", "grant", "--app-id", "00000000-0000-0000-0000-000000000001", "--app-name", "Claude Code", "--scope", "write_drafts", "--budget-usd", "0.50", "--json"],
            &["cloak", "demo", "firewall", "--json"],
            &["cloak", "taskmarket", "snapshot", "--json"], &["cloak", "taskmarket", "browse", "--status", "open"],
            &["cloak", "taskmarket", "inspect", "tm-1"], &["cloak", "taskmarket", "workspace", "tm-1"],
            &["cloak", "taskmarket", "stage", "--task-id", "tm-1", "--file", "out.json"],
            &["cloak", "taskmarket", "propose", "--kind", "claimTask", "--task-id", "tm-1"],
            &["cloak", "taskmarket", "retry", "00000000-0000-0000-0000-000000000001"],
            &["cloak", "taskmarket", "events", "--task-id", "tm-1"],
            &["cloak", "taskmarket", "recommend", "--category", "security", "--tags", "solidity"],
            &["cloak", "taskmarket", "playbook", "--category", "coding"],
            &["cloak", "taskmarket", "export-lora", "train.jsonl"],
            &["cloak", "taskmarket", "wallet", "status"], &["cloak", "taskmarket", "wallet", "create"],
            &["cloak", "taskmarket", "submissions", "tm-1"], &["cloak", "taskmarket", "submissions", "tm-1", "--manifest", "sub-1"],
            &["cloak", "taskmarket", "op-status", "00000000-0000-0000-0000-000000000001"], &["cloak", "taskmarket", "legal-status"], &["cloak", "taskmarket", "agent-config"],
            &["cloak", "siwa", "create", "Project Assistant", "--json"],
            &["cloak", "siwa", "list", "--json"],
            &["cloak", "siwa", "grant", "00000000-0000-0000-0000-000000000001", "--actions", "regents_check_in", "--max-calls", "5", "--json"],
            &["cloak", "siwa", "exec", "00000000-0000-0000-0000-000000000001", "--grant", "00000000-0000-0000-0000-000000000002", "--action", "regents_check_in", "--json"],
            &["cloak", "siwa", "audit", "--limit", "10", "--json"],
        ];
        for argv in cases { Cli::try_parse_from(*argv).unwrap_or_else(|e| panic!("failed {argv:?}: {e}")); }
    }

    #[test]
    fn renders_hardened_systemd_user_unit_and_registers_wired_app_key() {
        let unit = render_systemd_unit(Path::new("/usr/local/bin/cloak"), 8742, Some("http://127.0.0.1:11434"));
        for needle in ["[Unit]", "ExecStart=\"/usr/local/bin/cloak\" serve --port 8742 --local-url \"http://127.0.0.1:11434\"", "NoNewPrivileges=yes", "RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX", "UMask=0077", "WantedBy=default.target"] {
            assert!(unit.contains(needle), "missing {needle}");
        }
        let dir = tempfile::tempdir().unwrap();
        let key = generate_app_api_key();
        register_wired_app_key(dir.path(), "Claude Code", &key).unwrap();
        register_wired_app_key(dir.path(), "Claude Code", &key).unwrap();
        let apps: Vec<ConnectedAppRecord> = serde_json::from_slice(&fs::read(dir.path().join("connected-apps.json")).unwrap()).unwrap();
        assert_eq!(apps.len(), 1);
        assert!(apps[0].matches_key(&key));
    }

    #[test]
    fn p0_read_bounded_line_drains_oversized_tail_without_splitting_frames() {
        let input = b"{\"pad\":\"0123456789\"}{\"smuggled\":true}\n{\"legit\":1}\r\n";
        let mut cursor = BufReader::new(&input[..]);
        let mut out = Vec::new();
        assert_eq!(read_bounded_line(&mut cursor, &mut out, 16), BoundedLine::Oversized);
        assert!(out.is_empty());
        assert_eq!(read_bounded_line(&mut cursor, &mut out, 16), BoundedLine::Ok);
        assert_eq!(out, b"{\"legit\":1}");
        assert_eq!(read_bounded_line(&mut cursor, &mut out, 16), BoundedLine::Eof);
    }

    #[test]
    fn p0_models_unload_does_not_lie_success() {
        let res = run_models(ModelsAction::Unload { json: false });
        assert!(res.is_err());
        assert_eq!(run_models(ModelsAction::Unload { json: true }).unwrap(), ExitCode::FAILURE);
    }
}
