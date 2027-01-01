use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use clap::{Args, CommandFactory, Parser, Subcommand};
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
use cloak_core::benchmarks::{
    BENCH_TRUST_BOUNDARIES_URL, BenchAttribution, BenchEnvelope, BenchRunConfig, BenchStore,
    BenchSuiteKind, DEFAULT_BENCH_API_URL, check_submission_allowed, run_benchmark, sign_payload,
    submit_envelope, verify_envelope,
};
use cloak_core::job_record::{self, RecordCheck};
use cloak_core::pqc_audit::{self, PqcAuditReport, PqcStatus, PqcTlsProbeRequest};
use cloak_door::{
    CloudRouteSettings, CompositeUpstreamAdapter, DoorServer, DoorState, LoopbackUpstreamAdapter,
    MeshPeerConfig, MeshPeerRegistry, SenderSidecarClient, UpstreamAdapter,
    discover_loopback_servers, locate_llama_server, locate_sender_sidecar,
};
use serde::Serialize;
use serde_json::json;

#[cfg(all(feature = "hkv-lab", debug_assertions))]
mod hkv_lab;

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
    Status {
        /// Select a running desktop profile. Takes precedence over CLOAK_IPC_SOCKET.
        #[arg(long)] data_dir: Option<PathBuf>,
        #[arg(long)] json: bool,
    },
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
    Agents { #[arg(long, global = true)] json: bool, #[command(subcommand)] action: AgentsAction },
    /// Index and search local folders with SQLite FTS5 + Obsidian metadata (100% on-device).
    Rag { #[arg(long, global = true)] db: Option<PathBuf>, #[arg(long, global = true)] json: bool, #[command(subcommand)] action: RagAction },
    /// Export or inspect portable password-encrypted `.cloakvault` wallet backups.
    Vault { #[arg(long, global = true)] passphrase_env: Option<String>, #[arg(long, global = true)] json: bool, #[command(subcommand)] action: VaultAction },
    /// Inspect, pull, load, update, and manage local GGUF models and `models.user.toml` overrides.
    Models { #[command(subcommand)] action: ModelsAction },
    /// Pair, inspect, and manage zero-trust Cloak Mesh remote GPU hosts (pinned TLS 1.3 + Ed25519).
    Mesh { #[arg(long, global = true)] registry: Option<PathBuf>, #[arg(long, global = true)] json: bool, #[command(subcommand)] action: MeshAction },
    /// Validate or fetch Relay.link cross-rail bridge quotes across Arc, Base, Tempo, and Ethereum.
    Bridge { #[command(subcommand)] action: BridgeAction },
    /// Check Tor availability, the managed binary and cover traffic.
    Tor { #[command(subcommand)] action: TorAction },
    /// Run Windows HCS / Hyper-V sealed NIC-less Linux MicroVM preflight diagnostics.
    Hyperv { #[command(subcommand)] action: HypervAction },
    /// Inspect local build posture & formal verification catalog, or verify an exported CloudReceiptBundle.
    Trust { #[arg(long, global = true)] json: bool, #[command(subcommand)] action: TrustAction },
    /// Audit local SSH, TLS, and project folders for post-quantum readiness (offline by default).
    Pqc {
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        action: PqcAction,
    },
    /// Report live privacy, firewall, Tor, worker-sandbox, and formal verification posture.
    Posture { #[arg(long)] config: Option<PathBuf>, #[arg(long)] json: bool },
    /// Verify a downloaded Windows/Linux Cloak installer's SHA-256 against a release feed or digest.
    VerifyRelease(VerifyReleaseArgs),
    /// Manage the Linux `systemd --user` background service (`cloakd.service`) for Cloak Incognito.
    Service { #[arg(long, global = true)] json: bool, #[command(subcommand)] action: ServiceAction },
    /// Toggle the Regents Cloak Quick Bar in a running desktop session (ideal for Wayland WM shortcuts).
    Quickbar { #[arg(long)] app_bin: Option<PathBuf>, #[arg(long)] json: bool },
    /// Toggle the Regents Cloak 2-ring Radial Command Wheel in a running desktop session (ideal for Wayland WM shortcuts).
    Wheel { #[arg(long)] app_bin: Option<PathBuf>, #[arg(long)] json: bool },
    /// Manage your local Portable AI Profile (5 categories, Review Queue, JSON/Markdown import & export).
    Profile { #[arg(long)] data_dir: Option<PathBuf>, #[arg(long, global = true)] json: bool, #[command(subcommand)] action: ProfileAction },
    /// Capture, list, and triage owner-only Private Inbox notes and files.
    Inbox { #[arg(long)] data_dir: Option<PathBuf>, #[arg(long, global = true)] json: bool, #[command(subcommand)] action: InboxAction },
    /// Inspect, grant, revoke, and audit execution-boundary Personal Permission Center rules.
    Permissions { #[arg(long)] data_dir: Option<PathBuf>, #[arg(long, global = true)] json: bool, #[command(subcommand)] action: PermissionsAction },
    /// Run zero-network local verification demos (such as Secret Firewall Demo 03).
    Demo { #[command(subcommand)] action: DemoAction },
    /// Interact with Cloak's supervised Taskmarket engine (JSON-first for agents & power users).
    Taskmarket { #[arg(long)] data_dir: Option<PathBuf>, #[arg(long, global = true)] json: bool, #[command(subcommand)] action: TaskmarketAction },
    /// Manage native Cloak SIWA agent identities, Regents pairing, and grant-controlled typed signing.
    Siwa { #[arg(long)] data_dir: Option<PathBuf>, #[arg(long, global = true)] json: bool, #[command(subcommand)] action: SiwaAction },
    /// Check a signed record of a Sealed VM job, or show this computer's record key.
    Record { #[arg(long, global = true)] json: bool, #[command(subcommand)] action: RecordAction },
    /// Inspect Pearl Inference Platform status, cached catalog, local schema validation, and audit receipts.
    Pearl { #[arg(long)] data_dir: Option<PathBuf>, #[arg(long, global = true)] json: bool, #[command(subcommand)] action: PearlAction },
    /// Plan or inspect synthetic long-context trials locally.
    #[cfg(all(feature = "hkv-lab", debug_assertions))]
    HkvLab {
        #[command(subcommand)]
        action: hkv_lab::Action,
        #[arg(long, global = true)]
        json: bool,
    },
    /// Run 100% offline local LLM benchmarks, inspect/verify signed cloak-bench/1 receipts, or opt-in submit.
    Bench {
        #[arg(long, global = true)]
        data_dir: Option<PathBuf>,
        #[command(subcommand)]
        action: BenchAction,
    },
    /// Inspect and manage Personal Agent Home (PolicyEpoch, Project Context Packs, Proposals Inbox, Durable Jobs & Ed25519 Receipts).
    Home {
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long, global = true)]
        json: bool,
        #[command(subcommand)]
        action: HomeAction,
    },
    /// Report machine-readable CLI, platform, sandbox, and route capabilities for coding agents.
    Capabilities {
        /// Inspect saved policy instead of querying a running desktop.
        #[arg(long, conflicts_with = "data_dir")]
        config: Option<PathBuf>,
        /// Target the same running profile as cloak status --data-dir.
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
enum PqcAction {
    /// Scan this device offline (0 bytes sent).
    Scan,
    /// Scan a local project folder offline (0 bytes sent, symlinks refused).
    Repo { path: PathBuf },
    /// Show remediation guidance for a technology (or list all cookbooks).
    Guide { technology: Option<String> },
    /// Opt-in live TLS 1.3 X25519MLKEM768 probe (blocked automatically in Local only and Offline Session).
    Probe {
        host: String,
        #[arg(long, default_value_t = 443)]
        port: u16,
        #[arg(long)]
        config: Option<PathBuf>,
        /// Route the check through Tor using --tor-proxy.
        #[arg(long)]
        via_tor: bool,
        /// Loopback SOCKS5 URL or Unix socket path for Tor.
        #[arg(long)]
        tor_proxy: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum PearlAction {
    /// Show Pearl connection posture, residency, Store prompts declaration, and spend caps.
    Status,
    /// List cached live Pearl models from GET /models.
    Models { #[arg(long)] query: Option<String> },
    /// Locally validate a JSON payload against a JSON Schema file or string.
    ValidateJson { #[arg(long)] schema: String, #[arg(long)] candidate: String },
    /// Show recent redacted Pearl usage receipts.
    Receipts { #[arg(long, default_value_t = 20)] limit: u64 },
    /// Preview local Privacy Shield redaction, residency host, and cost without sending a request.
    Preview {
        #[arg(long)]
        model: Option<String>,
        #[arg(long, default_value = "")]
        system: String,
        #[arg(long)]
        prompt: String,
    },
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
    /// Read the key from this variable. Without an explicit key source or --app, use CLOAK_API_KEY.
    #[arg(long)] api_key_env: Option<String>,
    /// Optional Taskmarket task ID forwarded as X-Cloak-Task-Id for per-task Margin Guard & spend attribution.
    #[arg(long)] task: Option<String>,
    /// Optional TaskGrant ID forwarded as X-Cloak-Grant-Id.
    #[arg(long)] grant: Option<String>,
    /// Optional path to Cloak config.json used to enforce SecurityProfile and Offline Session on remote URLs.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Explicitly allow forwarding to a non-loopback HTTPS URL (e.g., Tailscale Serve).
    #[arg(long)] allow_remote_url: bool,
    /// Opt in to server-side compact discovery on the local loopback MCP endpoint (?compact=1).
    #[arg(long)]
    compact: bool,
}

#[derive(Debug, Args)]
struct AgentConnection {
    /// Connected coding tool, e.g. codex. Otherwise supply a named key variable or CLOAK_API_KEY.
    #[arg(long, conflicts_with = "api_key_env")]
    app: Option<String>,
    #[arg(long)]
    api_key_env: Option<String>,
    /// Select a running desktop profile. Its listener takes precedence over the default port.
    #[arg(long, conflicts_with = "port")]
    data_dir: Option<PathBuf>,
    #[arg(long)]
    port: Option<u16>,
}

#[derive(Debug, Args)]
struct DelegateArgs {
    #[command(flatten)]
    connection: AgentConnection,
    /// Local by default. Cloud requires approval. Waterfall is only available with delegate.
    #[arg(long)]
    target: Option<String>,
    /// Provider slug for --target cloud.
    #[arg(long)]
    provider: Option<String>,
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    max_tokens: Option<u64>,
}

#[derive(Debug, Subcommand)]
enum AgentsAction {
    /// Send one task from stdin through the connected app's existing Cloak permissions.
    Delegate(DelegateArgs),
    /// Inspect what a connected app can use, without starting any work.
    Find {
        #[command(flatten)]
        connection: AgentConnection,
        #[arg(default_value = "")]
        query: String,
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Start or steer a Nanocode task. Provide a prompt on stdin for start and redirect.
    Assign {
        #[command(flatten)]
        args: DelegateArgs,
        /// Repeat with provider=model to rotate new cloud tasks. Use the same order for each task.
        #[arg(long, value_name = "PROVIDER=MODEL", conflicts_with_all = ["model", "provider"])]
        rotate: Vec<String>,
        #[arg(default_value = "start", value_parser = ["start", "status", "pause", "step", "resume", "redirect", "stop"])]
        action: String,
        /// Fresh UUID to start. Supply the same UUID for subsequent commands.
        #[arg(long)]
        id: uuid::Uuid,
        /// Repeat to permit specific read actions for a local task.
        #[arg(long)]
        allow_tool: Vec<String>,
    },
    Detect { #[arg(long, default_value_t = DEFAULT_DOOR_PORT)] port: u16 },
    Wire {
        tool_id: String,
        #[arg(long, default_value_t = DEFAULT_DOOR_PORT)] port: u16,
        #[arg(long)] api_key: Option<String>,
    },
    Unwire { tool_id: String },
}

#[derive(Debug, Subcommand)]
enum RagAction {
    Index { path: PathBuf },
    Search { query: String, #[arg(long, default_value_t = 6)] limit: usize },
}

#[derive(Debug, Subcommand)]
enum VaultAction {
    Export { dest: PathBuf, #[arg(long)] credentials: Option<PathBuf> },
    Inspect { file: PathBuf },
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
    Status,
    Peers,
    Pair { #[arg(long)] id: String, #[arg(long)] name: String, #[arg(long)] url: String, #[arg(long)] spki_pin: String, #[arg(long)] pubkey: String, #[arg(long)] hmac_secret: Option<String>, #[arg(long)] tailscale_host: Option<String> },
    Unpair { id: String },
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
    Status { #[arg(long)] config: Option<PathBuf> },
    Verify { path: PathBuf },
}

#[derive(Debug, Subcommand)]
enum RecordAction {
    /// Say how strong a job record is: Altered, Signed, Pinned or Unreadable.
    Verify {
        file: PathBuf,
        /// Cloak's built `manifest.json`; a record is Pinned only when every piece it ran on matches its pins.
        #[arg(long)] manifest: Option<PathBuf>,
    },
    /// Show this computer's record key, to compare with the key a record names.
    Key { #[arg(long)] data_dir: Option<PathBuf> },
}

#[derive(Debug, Subcommand)]
enum BenchAction {
    /// Run an offline loopback benchmark (`speed-mem-v1` or 12-case `tool-call-v1`) and save a signed receipt.
    Run {
        #[arg(long, default_value = "speed-mem-v1")]
        suite: String,
        #[arg(long, default_value = "http://127.0.0.1:8742")]
        endpoint: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        quant: Option<String>,
        #[arg(long, default_value = "Local server")]
        runtime: String,
        #[arg(long)]
        adapter: Option<String>,
        #[arg(long)]
        draft_model: Option<String>,
        #[arg(long)]
        thinking: bool,
        /// Optional environment variable holding a loopback Bearer API key (never stored in receipts).
        #[arg(long)]
        api_key_env: Option<String>,
        /// Optional path to write the signed cloak-bench/1 JSON envelope.
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// List locally saved signed cloak-bench/1 receipts.
    List { #[arg(long)] json: bool },
    /// Inspect a cloak-bench/1 receipt file (displays decoded redacted payload and trust metadata).
    Inspect { file: PathBuf, #[arg(long)] json: bool },
    /// Cryptographically verify a cloak-bench/1 receipt's SHA-256 digest, privacy rules, and Ed25519 signature.
    Verify { file: PathBuf, #[arg(long)] json: bool },
    /// Preview exact redacted JSON and explicitly submit a signed receipt to regents.sh (requires --yes).
    Submit {
        file: PathBuf,
        /// Confirm sending the previewed redacted JSON to the benchmark API. Without --yes, prints preview only.
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        handle: Option<String>,
        #[arg(long)]
        x_handle: Option<String>,
        #[arg(long)]
        source_url: Option<String>,
        #[arg(long, default_value = DEFAULT_BENCH_API_URL)]
        api_url: String,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long)]
        json: bool,
    },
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
    Install { #[arg(long, default_value_t = DEFAULT_DOOR_PORT)] port: u16, #[arg(long)] local_url: Option<String>, #[arg(long)] no_enable: bool },
    Status,
    Uninstall { #[arg(long)] no_disable: bool },
}

#[derive(Debug, Subcommand)]
enum ProfileAction {
    List,
    Add { #[arg(long)] category: String, text: String },
    Approve { id: String },
    Delete { id: String },
    Import { path: PathBuf },
    Export,
}

#[derive(Debug, Subcommand)]
enum InboxAction {
    List,
    Capture { #[arg(long)] title: Option<String>, body: String },
    ImportFile { path: PathBuf },
    TriageProfile { id: String, #[arg(long, default_value = "what_ive_learned")] category: String },
    Delete { id: String },
}

#[derive(Debug, Subcommand)]
enum PermissionsAction {
    List,
    Grant {
        #[arg(long)] app_id: String,
        #[arg(long)] app_name: String,
        #[arg(long)] scope: String,
        #[arg(long, default_value = "one_hour")] duration: String,
        #[arg(long)] output_folder: Option<String>,
        #[arg(long)] budget_usd: Option<String>,
    },
    Revoke { grant_id: String },
    Audit,
}

#[derive(Debug, Subcommand)]
enum DemoAction { Firewall { #[arg(long)] json: bool } }

#[derive(Debug, Subcommand)]
enum TaskmarketAction {
    Snapshot,
    Browse { #[arg(long)] status: Option<String>, #[arg(long)] mode: Option<String>, #[arg(long)] tags: Option<String>, #[arg(long)] q: Option<String>, #[arg(long)] limit: Option<u32>, #[arg(long)] chain_id: Option<u64> },
    Inspect { task_id: String },
    Workspace { task_id: String, #[arg(long)] brief_file: Option<PathBuf> },
    Stage { #[arg(long)] task_id: String, #[arg(long)] file: PathBuf, #[arg(long)] name: Option<String>, #[arg(long, default_value = "application/octet-stream")] mime: String, #[arg(long, default_value = "final")] role: String, #[arg(long)] checks_json: Option<String> },
    Propose { #[arg(long)] kind: String, #[arg(long)] task_id: Option<String>, #[arg(long)] worker_address: Option<String>, #[arg(long)] submission_id: Option<String>, #[arg(long)] artifact_id: Option<String>, #[arg(long, default_value = "{}")] body_json: String, #[arg(long, default_value_t = 0)] escrow_micro_usd: u64, #[arg(long, default_value_t = 0)] fee_ceiling_micro_usd: u64 },
    Retry { op_id: String },
    Cancel { op_id: String },
    ActionQueue { #[arg(long, default_value_t = 20)] limit: u32 },
    Events { #[arg(long = "task-id")] task_ids: Vec<String> },
    Recommend { #[arg(long)] task_id: Option<String>, #[arg(long)] category: Option<String>, #[arg(long)] tags: Vec<String>, #[arg(long)] description: Option<String>, #[arg(long)] ram_gib: Option<u64> },
    Playbook { #[arg(long)] category: Option<String>, #[arg(long)] tags: Vec<String>, #[arg(long, default_value_t = 5)] limit: usize },
    ExportLora { output: PathBuf },
    Wallet { #[command(subcommand)] action: TaskmarketWalletAction },
    Submissions { task_id: String, #[arg(long)] manifest: Option<String> },
    OpStatus { op_id: String },
    LegalStatus,
    AgentConfig { #[arg(long, default_value_t = DEFAULT_DOOR_PORT)] port: u16 },
}

#[derive(Debug, Subcommand)]
enum TaskmarketWalletAction {
    Status,
    /// Back up the wallet before its address can receive funds.
    Create {
        /// New .cloakvault file. Keep a copy off this device.
        #[arg(long, value_name = "FILE")]
        backup: Option<PathBuf>,
        /// Name of the environment variable containing the passphrase. Defaults to piped stdin.
        #[arg(long, value_name = "NAME")]
        passphrase_env: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum HomeAction {
    /// Show live PolicyEpoch, Project Context Pack count, pending/stale proposals, active jobs, and verified receipts.
    Status,
    /// List Project Context Packs.
    Packs,
    /// List Proposals Inbox entries (including cross-domain pending proposals when --all-domains is set).
    Proposals { #[arg(long)] all_domains: bool },
    /// Inspect and SHA-256-verify the staged handoff draft for a proposal ID.
    Draft { proposal_id: String },
    /// Owner-approve and commit a staged handoff proposal bound to exact --proposal-hash and live --epoch.
    Approve {
        proposal_id: String,
        #[arg(long)] proposal_hash: String,
        #[arg(long)] epoch: u64,
    },
    /// Owner-deny or dismiss a pending/stale proposal and remove its staged draft.
    Deny {
        proposal_id: String,
        #[arg(long)] reason: Option<String>,
    },
    /// List Durable Jobs from JobJournal.
    Jobs,
    /// List and cryptographically verify Ed25519 ExecutionReceipts.
    Receipts { #[arg(long, default_value_t = 30)] limit: usize },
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

fn new_current_thread_rt(ctx: &str) -> Result<tokio::runtime::Runtime, CliErr> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().ctx(ctx)
}

fn block_on_current_thread<F: std::future::Future>(ctx: &str, fut: F) -> Result<F::Output, CliErr> {
    Ok(new_current_thread_rt(ctx)?.block_on(fut))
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
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        #[cfg(all(feature = "hkv-lab", debug_assertions))]
        Err(e) if e.use_stderr() && std::env::args_os().nth(1).is_some_and(|arg| arg == "hkv-lab") => {
            return hkv_lab::invalid("command");
        }
        Err(e) => e.exit(),
    };
    match cli.command {
        Commands::Status { data_dir, json } => run_status(data_dir, json),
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
        Commands::Agents { json, action } => run_cli(|| run_agents(action, json)),
        Commands::Rag { db, json, action } => run_cli(|| run_rag(db, action, json)),
        Commands::Vault { passphrase_env, json, action } => run_cli(|| run_vault(passphrase_env, action, json)),
        Commands::Models { action } => run_cli(|| run_models(action)),
        Commands::Mesh { registry, json, action } => run_cli(|| run_mesh(registry, action, json)),
        Commands::Bridge { action } => run_cli(|| run_bridge(action)),
        Commands::Tor { action } => run_tor(action),
        Commands::Hyperv { action } => run_hyperv(action),
        Commands::Trust { json, action } => run_trust(action, json),
        Commands::Pqc { json, action } => run_cli(|| run_pqc(action, json)),
        Commands::Posture { config, json } => run_trust_status(config, json),
        Commands::VerifyRelease(a) => run_verify_release(a),
        Commands::Service { json, action } => run_cli(|| run_service(action, json)),
        Commands::Quickbar { app_bin, json } => run_cli(|| run_desktop_overlay(app_bin, json, "toggle-quickbar", "--quickbar", "Quick Bar", "cloak quickbar")),
        Commands::Wheel { app_bin, json } => run_cli(|| run_desktop_overlay(app_bin, json, "toggle-wheel", "--wheel", "Command Wheel", "cloak wheel")),
        Commands::Profile { data_dir: d, json, action } => run_cli(|| run_profile(d, action, json)),
        Commands::Inbox { data_dir: d, json, action } => run_cli(|| run_inbox(d, action, json)),
        Commands::Permissions { data_dir: d, json, action } => run_cli(|| run_permissions(d, action, json)),
        Commands::Demo { action } => run_demo(action),
        Commands::Taskmarket { data_dir: d, json: _, action } => run_cli(|| run_taskmarket(d, action)),
        Commands::Siwa { data_dir: d, json, action } => run_cli(|| run_siwa(d, action, json)),
        Commands::Record { json, action } => run_cli(|| run_record(action, json)),
        Commands::Pearl { data_dir: d, json, action } => run_cli(|| run_pearl(d, json, action)),
        #[cfg(all(feature = "hkv-lab", debug_assertions))]
        Commands::HkvLab { action, json } => hkv_lab::run(action, json),
        Commands::Bench { data_dir: d, action } => run_cli(|| run_bench(d, action)),
        Commands::Home { data_dir: d, json, action } => run_cli(|| run_home(d, action, json)),
        Commands::Capabilities { config, data_dir, json } => run_cli(|| run_capabilities(config, data_dir, json)),
    }
}

fn run_capabilities(config: Option<PathBuf>, dir: Option<PathBuf>, json_out: bool) -> CliRes {
    let (profile, source, state) = if let Some(path) = config {
        let file = fs::File::open(path).map_err(|_| CliErr::fail("Could not read the selected Cloak config."))?;
        let cfg: CloakConfig = serde_json::from_reader(BufReader::new(file))
            .map_err(|_| CliErr::fail("Could not parse the selected Cloak config."))?;
        (Some(cfg.effective_security_profile().as_str().to_owned()), "config", None)
    } else if let Some(desktop) = desktop_ipc::query_status(dir).map_err(CliErr::fail)? {
        let state = desktop.state();
        let profile = if desktop.offline_session_enforced {
            SecurityProfile::LocalOnly.as_str().to_owned()
        } else {
            desktop.security_profile
        };
        (Some(profile), "cloakd", Some(state))
    } else {
        (None, "unavailable", None)
    };
    let cli = Cli::command();
    let payload = json!({
        "schemaVersion": 1,
        "cliVersion": env!("CARGO_PKG_VERSION"),
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "securityProfile": profile,
        "profileSource": source,
        "desktopState": state,
        "approvalBindingVersion": cloak_core::APPROVAL_BINDING_SCHEMA_VERSION,
        "doorRoutes": DoorRoute::ALL.iter().map(|r| r.as_str()).collect::<Vec<_>>(),
        "supportedCommands": cli.get_subcommands().map(|c| c.get_name()).collect::<Vec<_>>(),
        "platformCapabilities": {
            "macosNativeApp": cfg!(target_os = "macos"),
            "windowsHyperV": cfg!(target_os = "windows"),
            "linuxSandbox": cfg!(target_os = "linux"),
            "workerSandboxPosture": worker_sandbox_posture_summary(),
        },
        "honestyNote": "Routes describe build support. The active profile, app permissions and owner approvals determine access."
    });
    Ok(emit_json_or(json_out, &payload, |_| {
        println!(
            "cloak {} ({}/{}) · profile={} ({}) · routes={} · approvalBinding=v{}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            profile.as_deref().unwrap_or("unknown"),
            state.unwrap_or(source),
            DoorRoute::ALL.len(),
            cloak_core::APPROVAL_BINDING_SCHEMA_VERSION
        );
    }))
}

const OPEN_LIMIT: Duration = Duration::from_secs(30);

mod desktop_ipc {
    use cloak_core::storage;
    #[cfg(windows)]
    use cloak_core::trust_bundle::sha256_hex;
    use serde::Deserialize;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    const IPC_PROTOCOL_VERSION: u32 = 1;
    const MAX_FRAME_BYTES: usize = 64 * 1024;
    const IO_TIMEOUT: Duration = Duration::from_secs(2);
    #[cfg(unix)]
    const SOCKET_ENV: &str = "CLOAK_IPC_SOCKET";
    const ENDPOINT_FILE: &str = "cloakd.endpoint";

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub(super) struct DesktopStatus {
        pub(super) pid: u32,
        pub(super) locked: bool,
        pub(super) lock_reason: Option<String>,
        pub(super) security_profile: String,
        pub(super) apps_paused: bool,
        pub(super) offline_session_enforced: bool,
        pub(super) tor_available: bool,
        pub(super) token_tor: Option<bool>,
        pub(super) paranoid_mode: Option<bool>,
        pub(super) save_new_chats: Option<bool>,
        pub(super) cover_traffic: Option<String>,
        pub(super) rewriter_enabled: Option<bool>,
        pub(super) rewriter_ready: Option<bool>,
        pub(super) pause_save_pending: Option<bool>,
        pub(super) managed_engine_state: Option<String>,
        pub(super) managed_engine_kind: Option<String>,
        pub(super) door_suspended: Option<bool>,
        pub(super) service_generation: u64,
        pub(super) policy_epoch: u64,
        pub(super) door_running: bool,
        pub(super) door_paused: bool,
        pub(super) door_port: Option<u16>,
        pub(super) configured_door_port: u16,
    }

    impl DesktopStatus {
        pub(super) fn tor_label(&self) -> &'static str {
            if self.locked { "unknown (Cloak locked)" } else if self.tor_available { "available" } else { "unavailable" }
        }

        pub(super) fn state(&self) -> &'static str {
            if self.locked {
                "Locked"
            } else if self.apps_paused || self.door_paused {
                "Paused"
            } else {
                "Running"
            }
        }
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct IpcEnvelope {
        version: u32,
        ok: bool,
        data: Option<serde_json::Value>,
    }

    #[derive(Debug, Deserialize)]
    struct EndpointDescriptor {
        version: u32,
        endpoint: String,
    }

    #[cfg(windows)]
    fn dir_fingerprint16(dir: &Path) -> String {
        let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        sha256_hex(canon.to_string_lossy().as_bytes())[..16].to_owned()
    }

    fn read_endpoint_descriptor(data_dir: &Path) -> Option<String> {
        let bytes = storage::read_bounded_regular_file_if_present(
            &data_dir.join(ENDPOINT_FILE),
            4096,
            "cloakd endpoint",
        )
        .ok()??;
        let desc: EndpointDescriptor = serde_json::from_slice(&bytes).ok()?;
        (desc.version == IPC_PROTOCOL_VERSION).then_some(desc.endpoint)
    }

    #[cfg(unix)]
    fn unix_socket_candidate(data_dir: &Path) -> Option<PathBuf> {
        let direct = data_dir.join("cloakd.sock");
        if direct.exists() {
            return Some(direct);
        }
        read_endpoint_descriptor(data_dir).map(PathBuf::from)
    }

    #[cfg(unix)]
    async fn send_request_async(path: &Path, request: &str) -> Option<String> {
        use std::os::unix::fs::MetadataExt;
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use tokio::net::UnixStream;

        if !storage::unix_socket_owned_by_self(path) {
            return None;
        }
        let owner_uid = fs::symlink_metadata(path).ok()?.uid();
        let mut stream = tokio::time::timeout(IO_TIMEOUT, UnixStream::connect(path))
            .await
            .ok()?
            .ok()?;
        let peer_uid = stream.peer_cred().ok()?.uid();
        if peer_uid != owner_uid {
            return None;
        }
        tokio::time::timeout(IO_TIMEOUT, async move {
            stream.write_all(request.as_bytes()).await.ok()?;
            stream.write_all(b"\n").await.ok()?;
            stream.flush().await.ok()?;
            let mut reader = BufReader::new(stream);
            let mut buf = Vec::new();
            let n = (&mut reader)
                .take((MAX_FRAME_BYTES + 1) as u64)
                .read_until(b'\n', &mut buf)
                .await
                .ok()?;
            if n == 0 || n > MAX_FRAME_BYTES {
                return None;
            }
            String::from_utf8(buf).ok()
        })
        .await
        .ok()?
    }

    #[cfg(windows)]
    async fn send_request_async(data_dir: &Path, request: &str) -> Option<String> {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::os::windows::fs::OpenOptionsExt;

        let endpoint = read_endpoint_descriptor(data_dir)?;
        let fp16 = dir_fingerprint16(data_dir);
        let prefix = r"\\.\pipe\sh.regents.cloak.desktop.daemon.";
        if !endpoint.starts_with(prefix) || !endpoint.ends_with(&format!(".{fp16}")) {
            return None;
        }
        let req_owned = format!("{request}\n");
        tokio::time::timeout(
            IO_TIMEOUT,
            tokio::task::spawn_blocking(move || {
                const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
                let mut pipe = fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .security_qos_flags(SECURITY_IDENTIFICATION)
                    .open(&endpoint)
                    .ok()?;
                pipe.write_all(req_owned.as_bytes()).ok()?;
                pipe.flush().ok()?;
                let mut reader = BufReader::new(pipe);
                let mut buf = Vec::new();
                let n = (&mut reader)
                    .take((MAX_FRAME_BYTES + 1) as u64)
                    .read_until(b'\n', &mut buf)
                    .ok()?;
                if n == 0 || n > MAX_FRAME_BYTES {
                    return None;
                }
                String::from_utf8(buf).ok()
            }),
        )
        .await
        .ok()?
        .ok()?
    }

    #[cfg(not(any(unix, windows)))]
    async fn send_request_async(_: &Path, _: &str) -> Option<String> {
        None
    }

    pub(super) fn query_status(dir: Option<PathBuf>) -> Result<Option<DesktopStatus>, &'static str> {
        #[cfg(unix)]
        let socket = std::env::var_os(SOCKET_ENV).filter(|s| dir.is_none() && !s.is_empty());
        let explicit = dir.is_some();
        #[cfg(unix)]
        let explicit = explicit || socket.is_some();
        let target = dir.unwrap_or_else(storage::default_data_dir);
        #[cfg(unix)]
        let status = socket.map(PathBuf::from).or_else(|| unix_socket_candidate(&target)).as_deref().and_then(read_status);
        #[cfg(not(unix))]
        let status = read_status(&target);
        if explicit && status.is_none() {
            return Err("The selected Cloak profile is unavailable.");
        }
        Ok(status)
    }

    fn read_status(target: &Path) -> Option<DesktopStatus> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        let raw = rt.block_on(send_request_async(
            target,
            r#"{"version":1,"command":"status"}"#,
        ))?;
        let env: IpcEnvelope = serde_json::from_str(raw.trim()).ok()?;
        if env.version != IPC_PROTOCOL_VERSION || !env.ok {
            return None;
        }
        serde_json::from_value(env.data?).ok()
    }
}

fn format_desktop_ipc_status(st: &desktop_ipc::DesktopStatus, json_mode: bool) -> String {
    let state = st.state();
    if json_mode {
        return serde_json::to_string(&json!({
            "version": 1,
            "source": "cloakd",
            "state": state,
            "pid": st.pid,
            "locked": st.locked,
            "lockReason": st.lock_reason,
            "securityProfile": st.security_profile,
            "appsPaused": st.apps_paused,
            "offlineSessionEnforced": st.offline_session_enforced,
            "torAvailable": st.tor_available,
            "tokenTor": st.token_tor,
            "paranoidMode": st.paranoid_mode,
            "saveNewChats": st.save_new_chats,
            "coverTraffic": st.cover_traffic,
            "rewriterEnabled": st.rewriter_enabled,
            "rewriterReady": st.rewriter_ready,
            "pauseSavePending": st.pause_save_pending,
            "managedEngineState": st.managed_engine_state,
            "managedEngineKind": st.managed_engine_kind,
            "doorSuspended": st.door_suspended,
            "serviceGeneration": st.service_generation,
            "policyEpoch": st.policy_epoch,
            "doorRunning": st.door_running,
            "doorPaused": st.door_paused,
            "doorPort": st.door_port,
            "configuredDoorPort": st.configured_door_port,
        }))
        .unwrap_or_default();
    }
    let door = match st.door_port {
        Some(port) if st.door_running => format!("listening on http://127.0.0.1:{port}"),
        _ if st.door_suspended == Some(true) => "suspended".into(),
        _ => format!("stopped (configured port {})", st.configured_door_port),
    };
    let mut lines = vec![
        format!("Cloak ({state}, pid {})", st.pid),
        format!(
            "Profile: {} · epoch {} · gen {}",
            st.security_profile, st.policy_epoch, st.service_generation
        ),
        format!("Door: {door}"),
        format!("Tor: {}", st.tor_label()),
    ];
    if st.pause_save_pending == Some(true) {
        lines.push("Connected Apps paused. Save pending.".into());
    }
    if let Some(enabled) = st.token_tor {
        let label = if st.offline_session_enforced || st.security_profile == "localOnly" {
            "off"
        } else if enabled && !st.tor_available {
            "waiting for Tor"
        } else if enabled {
            "Tor"
        } else {
            "Direct HTTPS"
        };
        lines.push(format!("Shared Cloud route: {label}"));
    }
    if let Some(engine) = st.managed_engine_state.as_deref() {
        let kind = st.managed_engine_kind.as_deref().map(|k| format!(" ({k})")).unwrap_or_default();
        lines.push(format!("Managed engine: {engine}{kind}"));
    }
    if st.offline_session_enforced {
        lines.push("Offline session: enforced".into());
    }
    if let Some(reason) = st.lock_reason.as_deref().filter(|r| !r.is_empty()) {
        lines.push(format!("Lock reason: {reason}"));
    }
    lines.join("\n")
}

fn run_status(dir: Option<PathBuf>, json: bool) -> ExitCode {
    match desktop_ipc::query_status(dir) {
        Ok(Some(st)) => {
            println!("{}", format_desktop_ipc_status(&st, json));
            ExitCode::SUCCESS
        }
        Ok(None) => run_control(control::Command::Status, ControlArgs { json }),
        Err(error) => {
            let (text, _) = control_output(Err(control::ControlError::Failed(error.into())), json);
            println!("{text}");
            ExitCode::FAILURE
        }
    }
}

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
    let configured_port = cfg.door_port;
    let ignored_overrides = args.route.is_some() || args.profile.is_some() || args.local_url.is_some();

    // An existing owner can be alive while its listener is stopped. Never start a second
    // writer or tell a caller to send requests to a configured but unbound port.
    let attached = if let Some(st) = desktop_ipc::query_status(None).map_err(CliErr::fail)? {
        if st.locked {
            return Err(CliErr::fail("Unlock Cloak to resume app requests."));
        }
        if st.apps_paused || st.door_paused {
            return Err(CliErr::fail("Resume Connected Apps in Cloak."));
        }
        let port = st.door_port.filter(|_| st.door_running && st.door_suspended != Some(true))
            .ok_or_else(|| CliErr::fail("Cloak is open. Connected Apps is not listening."))?;
        Some((port, format!("desktop service (profile={}, epoch={})", st.security_profile, st.policy_epoch)))
    } else if let Ok(resp) = control::send(control::Command::Status) {
        if resp.status.state == control::State::Paused {
            return Err(CliErr::fail("Cloak is paused. Run `cloak resume` to allow app requests."));
        }
        let live = rt.block_on(async {
            if cloak_door::verify_door_connection(args.port, None).await.ok {
                Some(args.port)
            } else if configured_port != args.port && cloak_door::verify_door_connection(configured_port, None).await.ok {
                Some(configured_port)
            } else {
                None
            }
        }).ok_or_else(|| CliErr::fail("Cloak is open. Connected Apps is not listening."))?;
        Some((live, format!("profile service ({})", resp.status.state.title())))
    } else {
        None
    };
    if let Some((port, name)) = attached {
        eprintln!("Attached to running Cloak {name} on http://127.0.0.1:{port} (OpenAI: http://127.0.0.1:{port}/v1).");
        if ignored_overrides {
            eprintln!("The running service controls routing. --route, --profile and --local-url apply only in standalone mode.");
        }
        if args.print_key {
            eprintln!("Manage app keys in Connected Apps or with `cloak agents wire`.");
        }
        return Ok(ExitCode::SUCCESS);
    }

    // Even when the desktop control socket is absent (e.g. another standalone `cloak serve` is
    // already running), attach cleanly to a live Cloak Door listener on `args.port` rather than
    // spawning a second DoorState over the same spend-ledger and connected-apps files.
    let existing_door = rt.block_on(cloak_door::verify_door_connection(args.port, None));
    if existing_door.ok {
        eprintln!(
            "Attached to running Cloak Incognito on http://127.0.0.1:{} \
             (OpenAI: http://127.0.0.1:{}/v1) — reusing live Door instance.",
            args.port, args.port
        );
        if ignored_overrides {
            eprintln!(
                "Note: --route/--profile/--local-url apply only when starting a standalone Door."
            );
        }
        if args.print_key {
            eprintln!(
                "Note: Existing Door already manages its own keys (use `cloak agents wire` or Connected Apps)."
            );
        }
        return Ok(ExitCode::SUCCESS);
    }

    cfg.door_port = args.port;
    if let Some(ref raw) = args.route {
        cfg.default_route = DoorRoute::from_cli_slug(raw).ok_or_else(|| {
            let valid = DoorRoute::ALL.iter().map(|r| r.as_str()).collect::<Vec<_>>().join("|");
            CliErr::fail(format!("cloak serve: invalid --route '{raw}' (expected {valid})"))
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
    let neural_enabled = cfg.neural_pii;
    let state = DoorState::new(cfg, SpendLedger::open_live(Some(data_dir.join("spend-ledger.json")), 200), upstream)
        .with_apps_path(data_dir.join("connected-apps.json"));
    let neural_mgr = Arc::new(cloak_core::NeuralPiiManager::new(
        data_dir.join("models").join("newmean-pii"),
    ));
    if neural_enabled && neural_mgr.is_installed_on_disk() {
        let _ = neural_mgr.refresh_install_state(true);
    }
    state.set_neural_pii(
        Arc::new(CliAutoReloadNeuralPii(neural_mgr)) as Arc<dyn cloak_core::NeuralSpanDetector>,
    );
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

fn log_mcp_oversized(eng: &MCPFirewallEngine, logger: &Option<Arc<MCPAuditLogger>>, dir: &str, max_bytes: usize) {
    if let MCPFirewallDecision::Drop { audit } = eng.drop_oversized(dir) {
        log_mcp(logger, &audit);
        eprintln!("cloak mcp-proxy: dropped oversized {dir} (> {max_bytes} bytes)");
    }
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
                log_mcp_oversized(&eng_in, &log_in, "request", max_bytes);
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
                log_mcp_oversized(&eng_out, &log_out, "response", max_bytes);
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

struct CliAutoReloadNeuralPii(Arc<cloak_core::NeuralPiiManager>);

impl CliAutoReloadNeuralPii {
    fn ensure_loaded(&self) {
        if matches!(self.0.status(), cloak_core::NeuralPiiStatus::Installed) {
            let _ = self.0.refresh_install_state(true);
        }
    }
}

impl cloak_core::NeuralSpanDetector for CliAutoReloadNeuralPii {
    fn check_ready(&self) -> Result<(), cloak_core::NeuralDetectionError> {
        self.ensure_loaded();
        cloak_core::NeuralSpanDetector::check_ready(self.0.as_ref())
    }

    fn detect_spans(
        &self,
        text: &str,
    ) -> Result<Vec<cloak_core::NeuralSpan>, cloak_core::NeuralDetectionError> {
        self.ensure_loaded();
        cloak_core::NeuralSpanDetector::detect_spans(self.0.as_ref(), text)
    }
}

fn check_mcp_bridge_target_policy(
    url: &str,
    allow_remote_url: bool,
    config_path: Option<&Path>,
) -> Result<bool, String> {
    let trimmed = url.trim();
    let is_loopback = cloak_core::remote_mcp::is_loopback_http_url(trimmed);
    if is_loopback {
        return Ok(true);
    }
    if !allow_remote_url {
        return Err(format!(
            "cloak mcp-bridge: refusing non-loopback MCP URL '{trimmed}' without --allow-remote-url."
        ));
    }
    if !cloak_core::remote_mcp::is_https_url(trimmed) {
        return Err(format!(
            "cloak mcp-bridge: refusing non-HTTPS remote MCP URL '{trimmed}'; remote targets require https://."
        ));
    }
    let resolved_path = match config_path {
        Some(p) => {
            if !p.is_file() {
                return Err(format!(
                    "cloak mcp-bridge: config file '{}' does not exist or is not a regular file.",
                    p.display()
                ));
            }
            p.to_path_buf()
        }
        None => CloakConfig::default_path(),
    };
    let cfg = CloakConfig::load_or_default(&resolved_path);
    if cfg.offline_session_enforced {
        return Err(
            "cloak mcp-bridge: Offline Session is active — remote MCP forwarding is blocked."
                .into(),
        );
    }
    if cfg.security_profile() != SecurityProfile::PrivateCloud {
        return Err(format!(
            "cloak mcp-bridge: remote MCP forwarding requires PrivateCloud (All modes); blocked under {}.",
            cfg.security_profile().as_str()
        ));
    }
    Ok(false)
}

fn mcp_key(
    key: Option<String>,
    key_env: Option<String>,
    app: Option<String>,
    is_loopback: bool,
) -> Result<String, CliErr> {
    // A named source selects its own permissions. Never borrow an unrelated shell key.
    match (key, key_env, app) {
        (Some(key), _, _) => Some(key),
        (_, Some(name), _) => std::env::var(name).ok(),
        (_, _, Some(id)) if is_loopback => storage::user_home_dir().and_then(|home| AgentAutoWirer::wired_api_key(&id, &home)),
        (_, _, Some(_)) => None,
        _ => std::env::var("CLOAK_API_KEY").ok(),
    }
    .map(|s| s.trim().to_owned())
    .filter(|s| !s.is_empty())
    .ok_or_else(|| {
        if is_loopback {
            CliErr::fail("No key for this connection. Reconnect the app or choose a key with --api-key-env.")
        } else {
            CliErr::fail("cloak mcp-bridge: choose a remote lease token with --api-key-env. Local app keys stay on this device.")
        }
    })
}

struct Assignment {
    action: String,
    id: uuid::Uuid,
    allow_tool: Vec<String>,
    rotate: Vec<String>,
}

fn run_delegate(args: DelegateArgs, assignment: Option<Assignment>, json_out: bool) -> CliRes {
    let mut task = json!({});
    let tool = if let Some(Assignment {action, id, allow_tool: allowed, rotate}) = assignment {
        if !rotate.is_empty() {
            if args.target.as_deref()!=Some("cloud") || action!="start" || rotate.len()<2 {
                return Err(CliErr::fail("Use --target cloud and at least two --rotate provider=model pairs on start."));
            }
            let mut pairs = Vec::new();
            for entry in rotate {
                let (provider, model) = entry.split_once('=')
                    .ok_or_else(||CliErr::fail("Expected --rotate provider=model."))?;
                pairs.push(json!({"provider":provider,"model":model}));
            }
            task["roundRobin"]=json!(pairs);
        }
        task["taskId"] = json!(id);
        task["action"] = json!(action);
        if !allowed.is_empty() {
            task["allowedTools"] = json!(allowed);
        }
        "cloak_assign"
    } else {
        cloak_door::delegate_mcp::TOOL_NAME
    };
    if matches!(task["action"].as_str(), None | Some("start" | "redirect")) {
        let mut prompt = String::new();
        io::stdin().take((4 * cloak_door::delegate_mcp::MAX_PROMPT_CHARS + 1) as u64)
            .read_to_string(&mut prompt).ctx("Read the task from stdin")?;
        task["prompt"] = json!(prompt);
    }
    if let Some(target) = args.target {
        task["target"] = json!(target);
    }
    if let Some(provider) = args.provider {
        task["provider"] = json!(provider);
    }
    if let Some(model) = args.model {
        task["model"] = json!(model);
    }
    if let Some(limit) = args.max_tokens {
        task["maxTokens"] = json!(limit);
    }
    run_agent_call(args.connection, tool, task, json_out)
}

// Keep approval, model selection, spending and receipts in the existing MCP handler.
fn run_agent_call(args: AgentConnection, tool: &str, task: serde_json::Value, json_out: bool) -> CliRes {
    let port = match args.port {
        Some(port) => port,
        None => match desktop_ipc::query_status(args.data_dir).map_err(CliErr::fail)? {
            Some(st) => st.door_port.ok_or_else(|| CliErr::fail("Open Connected Apps and start the listener."))?,
            None => DEFAULT_DOOR_PORT,
        },
    };
    let key = mcp_key(None, args.api_key_env, args.app, true)?;
    let request = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": tool, "arguments": task }
    });
    let url = format!("http://127.0.0.1:{port}/v1/context/mcp");
    let task_id = std::env::var("CLOAK_TASK_ID").ok();
    let grant_id = std::env::var("CLOAK_GRANT_ID").ok();
    let response = block_on_current_thread("cloak agents delegate", cloak_core::forward_mcp_jsonrpc_http(
        &url, &key, request.to_string().as_bytes(), task_id.as_deref(), grant_id.as_deref(), false,
    ))??.ok_or_else(|| CliErr::fail("No response from Cloak."))?;
    let result: serde_json::Value = serde_json::from_slice(&response).ctx("Read the delegation result")?;
    if let Some(err) = result.get("error") {
        if json_out {
            println!("{}", json!({"error": err}));
            return Ok(ExitCode::FAILURE);
        }
        return Err(CliErr::fail(err["message"].as_str().unwrap_or("Delegation failed.")));
    }
    let data = &result["result"]["structuredContent"];
    if !data.is_object() {
        return Err(CliErr::fail("Missing response from Cloak."));
    }
    let text = match tool {
        "cloak_assign" => data["answer"].as_str(),
        "cloak_find_integrations" => None,
        _ => Some(data["reply"].as_str().ok_or_else(|| CliErr::fail("Missing delegated response."))?),
    };
    let code = emit_json_or(json_out, data, |result| {
        if let Some(reply) = text {
            let printable: String = reply.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect();
            println!("{printable}");
        } else {
            println!("{result:#}");
        }
    });
    Ok(if data.get("error").is_some() { ExitCode::FAILURE } else { code })
}

fn run_mcp_bridge(args: McpBridgeArgs) -> CliRes {
    let url = args
        .url
        .unwrap_or_else(|| format!("http://127.0.0.1:{}/v1/context/mcp", args.port));
    if args.compact && args.allow_remote_url {
        return Err(CliErr::invalid("cloak mcp-bridge: --compact cannot be used with --allow-remote-url."));
    }
    let is_loopback =
        check_mcp_bridge_target_policy(&url, args.allow_remote_url, args.config.as_deref())
            .map_err(CliErr::fail)?;
    let url = if args.compact {
        cloak_core::remote_mcp::compact_loopback_mcp_url(&url).ok_or_else(|| {
            CliErr::invalid("cloak mcp-bridge: --compact is only supported for local loopback MCP endpoints.")
        })?
    } else {
        url
    };
    let token = mcp_key(args.api_key, args.api_key_env, args.app, is_loopback)?;
    let task_id = args.task.or_else(|| std::env::var("CLOAK_TASK_ID").ok());
    let grant_id = args.grant.or_else(|| std::env::var("CLOAK_GRANT_ID").ok());
    let rt = new_current_thread_rt("cloak mcp-bridge: runtime")?;
    let (stdin, stdout) = (io::stdin(), io::stdout());
    let forward = |line: &[u8]| {
        let result = rt.block_on(cloak_core::forward_mcp_jsonrpc_http(
            &url, &token, line, task_id.as_deref(), grant_id.as_deref(), args.allow_remote_url,
        ));
        let mut out = stdout.lock();
        match result {
            Ok(Some(resp)) => {
                let _ = out.write_all(&resp);
                if !resp.ends_with(b"\n") { let _ = out.write_all(b"\n"); }
            }
            Ok(None) => return,
            Err(msg) => {
                let id = serde_json::from_slice::<serde_json::Value>(line).ok().and_then(|v| v.get("id").cloned());
                let _ = writeln!(out, "{}", json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":msg}}));
            }
        }
        let _ = out.flush();
    };
    // Keep this client's input open for steering while its assignment is running.
    // Reply IDs preserve correlation. Only hold stdout while writing a complete line.
    std::thread::scope(|scope| {
        let mut active: Option<std::thread::ScopedJoinHandle<'_, ()>> = None;
        pump_lines(stdin.lock(), 5 * 1024 * 1024, |line| {
            let start = serde_json::from_slice::<serde_json::Value>(line).ok().filter(|req| {
                is_loopback && req["method"] == "tools/call" && req["params"]["name"] == "cloak_assign"
                    && req["params"]["arguments"]["action"] == "start"
            });
            if let Some(req) = start {
                if active.as_ref().is_some_and(|h| !h.is_finished()) {
                    let error = json!({"code":-32000,"message":"This bridge has a running task. Check status or stop it first."});
                    let mut out = stdout.lock();
                    let _ = writeln!(out, "{}", json!({"jsonrpc":"2.0","id":req["id"],"error":error}));
                    let _ = out.flush();
                    return true;
                }
                if let Some(prev) = active.take() { let _ = prev.join(); }
                let body = line.to_owned();
                let send = &forward;
                active = Some(scope.spawn(move || send(&body)));
            } else {
                forward(line);
            }
            true
        }, || {
            let mut out = stdout.lock();
            let error = json!({"code":-32600,"message":"MCP JSON-RPC line exceeded 5 MiB limit"});
            let _ = writeln!(out, "{}", json!({"jsonrpc":"2.0","id":null,"error":error}));
            let _ = out.flush();
            true
        });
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

fn run_agents(action: AgentsAction, json: bool) -> CliRes {
    let home = storage::user_home_dir().unwrap_or_else(|| PathBuf::from("."));
    match action {
        AgentsAction::Delegate(args) => run_delegate(args, None, json),
        AgentsAction::Find { connection, query, offset } => {
            run_agent_call(connection, "cloak_find_integrations", json!({"query":query,"offset":offset}), json)
        }
        AgentsAction::Assign { args, action, id, allow_tool, rotate } => {
            run_delegate(args, Some(Assignment { action, id, allow_tool, rotate }), json)
        }
        AgentsAction::Detect { port } => {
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
        AgentsAction::Wire { tool_id, port, api_key } => {
            let base = format!("http://127.0.0.1:{port}");
            let tool = DetectedCodingTool {
                id: tool_id.clone(),
                name: LocalToolDetector::spec_by_id(&tool_id).map(|s| s.name.to_string()).unwrap_or_else(|| tool_id.clone()),
                path: tool_id, wired: false, wsl: false,
            };
            let generated_key = api_key.is_none();
            let dir = storage::default_data_dir();
            let prime_profile = (tool.id == "prime-agent").then(|| {
                let path = storage::default_config_dir().join("config.json");
                if path.exists() { PrimeModelProfile::from_config(&CloakConfig::load_or_default(&path), None, false) }
                else { PrimeModelProfile::conservative_fallback() }
            });
            let write = |key: &str| AgentAutoWirer::wire_with_options(
                &tool, &base, &format!("{base}/v1"), key,
                &home, None, cloak_core::TargetShell::current(), prime_profile.as_ref(),
            ).map_err(io::Error::other);
            let out = if let Some(key) = api_key {
                register_wired_app_key(&dir, &tool.name, &key).ctx("cloak agents wire")?;
                write(&key).ctx("cloak agents wire")?
            } else {
                edit_cli_apps(&dir, |apps| {
                    // Older and manually linked apps have no CLI owner. Keep their existing limits
                    // without claiming the right to revoke their shared credential.
                    if let Some(spec) = LocalToolDetector::spec_by_id(&tool.id)
                        && AgentAutoWirer::is_wired(spec.id, &base, &format!("{base}/v1"), &home)
                        && let Some(key) = AgentAutoWirer::wired_api_key(spec.id, &home)
                        && apps.iter().any(|a| a.name == spec.name && a.matches_key(&key))
                    {
                        return Ok((false, write(&key)?));
                    }
                    let key = generate_app_api_key();
                    let out = write(&key)?;
                    let mut next = ConnectedAppRecord::new(&tool.name, &key);
                    if let Some(app) = apps.iter_mut().find(|a| a.cli_tool.as_ref() == Some(&tool.id)) {
                        // Reconnecting a reset client must preserve its permissions and spend limits.
                        app.key_sha256_hex = next.key_sha256_hex;
                    } else {
                        next.cli_tool = Some(tool.id.clone());
                        apps.push(next);
                    }
                    Ok((true, out))
                }).ctx("cloak agents wire")?
            };
            Ok(emit_json_or(json, &out, |o| {
                println!("Wired {} ({})\n{}", o.tool_name, o.config_path, o.summary);
                if let Some(hint) = &o.launch_hint { println!("Next: {hint}"); }
                #[cfg(target_os = "macos")]
                if generated_key {
                    eprintln!(concat!(
                        "Note: key registered in connected-apps.json for `cloak serve`. ",
                        "If using the native macOS Cloak.app, pass an API key from Cloak.app ",
                        "via --api-key or click Connect in Cloak → Connected Apps."
                    ));
                }
                #[cfg(not(target_os = "macos"))]
                let _ = generated_key;
            }))
        }
        AgentsAction::Unwire { tool_id } => {
            let revoked = edit_cli_apps(&storage::default_data_dir(), |apps| {
                let before = apps.len();
                apps.retain(|a| a.cli_tool.as_ref() != Some(&tool_id));
                let removed = before != apps.len();
                Ok((removed, removed))
            }).ctx("cloak agents unwire")?;
            let changed = AgentAutoWirer::unwire(&tool_id, &home, None).ctx("cloak agents unwire")? || revoked;
            let result = json!({ "toolId": tool_id, "unwired": changed, "revokedCliAccess": revoked });
            Ok(emit_json_or(json, &result, |_| {
                if revoked { println!("Disconnected {tool_id} and revoked its CLI access."); }
                else if changed { println!("Removed {tool_id} settings. Manage existing keys in Connected Apps."); }
                else { println!("No Cloak wiring found for {tool_id}."); }
            }))
        }
    }
}

fn edit_cli_apps<T>(
    dir: &Path,
    edit: impl FnOnce(&mut Vec<ConnectedAppRecord>) -> io::Result<(bool, T)>,
) -> io::Result<T> {
    let path = dir.join("connected-apps.json");
    cloak_core::TypedStore::with_max_bytes(path, cloak_core::DEFAULT_JOURNAL_MAX_BYTES)
        .mutate_typed(edit, |e| e, |e| e).map(|(_, result)| result)
}

fn register_wired_app_key(dir: &Path, name: &str, key: &str) -> io::Result<()> {
    edit_cli_apps(dir, |apps| {
        let add = !apps.iter().any(|a| a.matches_key(key));
        if add { apps.push(ConnectedAppRecord::new(name, key)); }
        Ok((add, ()))
    })
}

fn run_rag(db: Option<PathBuf>, action: RagAction, json: bool) -> CliRes {
    let db_path = db.unwrap_or_else(LocalFolderRagIndex::default_db_path);
    match action {
        RagAction::Index { path } => {
            let mut idx = LocalFolderRagIndex::open(&db_path).ctx("cloak rag index")?;
            let summary = idx.add_and_index_folder(&path).ctx("cloak rag index")?;
            Ok(emit_json_or(json, &summary, |s| {
                println!("Indexed {} ({}) — {} files, {} chunks, {} tags, {} wikilinks.", s.name, s.path, s.file_count, s.chunk_count, s.tag_count, s.wikilink_count);
            }))
        }
        RagAction::Search { query, limit } => {
            let idx = LocalFolderRagIndex::open(&db_path).ctx("cloak rag search")?;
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

fn run_vault(passphrase_env: Option<String>, action: VaultAction, json: bool) -> CliRes {
    let ctx = match action { VaultAction::Export { .. } => "cloak vault export", VaultAction::Inspect { .. } => "cloak vault inspect" };
    let pass = read_passphrase(passphrase_env.as_deref()).ctx(ctx)?;
    match action {
        VaultAction::Export { dest, credentials } => {
            let store = match credentials {
                Some(p) => {
                    let dir = p.parent().filter(|d| !d.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(storage::default_data_dir);
                    EncryptedCredentialStore::open(p, SecretStore::new(dir))
                }
                None => EncryptedCredentialStore::open_default(),
            }.ctx(ctx)?;
            let summary = store.export_cloakvault(&pass, &dest).ctx(ctx)?;
            Ok(emit_json_or(json, &summary, |s| println!("{} (sha256: {})", s.summary, s.sha256_prefix)))
        }
        VaultAction::Inspect { file } => {
            let summary = EncryptedCredentialStore::inspect_cloakvault(&file, &pass).ctx(ctx)?;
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
            let list = block_on_current_thread("cloak models ps", discover_loopback_servers(Duration::from_millis(timeout_ms.clamp(100, 5000))))?;
            Ok(emit_json_or(json, &list, |l| {
                if l.is_empty() {
                    println!("No running local model servers.");
                } else {
                    for s in l {
                        let detail = if s.models.is_empty() {
                            format!("({})", s.health_status.as_deref().unwrap_or("loading"))
                        } else {
                            s.models.join(", ")
                        };
                        println!("{} ({}): {}", s.kind, s.base_url, detail);
                    }
                }
            }))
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
            let updates = block_on_current_thread("cloak models update", check_model_updates(cfg.security_profile(), &inst, &base))?.ctx("cloak models update")?;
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
            let q = cloak_model_share::openface::OpenFaceBrowseQuery {
                mirror_url: mirror, query, repo_type: Some("model".into()), category: None, health,
                sort_by: Some("seeders_desc".into()), limit: Some(limit), offset: None,
                max_size_bytes: max_gb.map(|g| g.saturating_mul(1_000_000_000)), safe_only,
                official_only: false,
            };
            let res = block_on_current_thread("cloak models openface-search", cloak_model_share::openface::fetch_openface_browse(&q, cfg.security_profile(), cfg.offline_session_enforced))?
                .ctx("cloak models openface-search")?;
            Ok(emit_json_or(json, &res, |r| {
                println!("OpenFace mirror {} ({} on this page)", r.mirror_url, r.items.len());
                for row in &r.items {
                    let it = &row.item;
                    println!("  {} @ {} {}", it.repo_type, it.revision, row.selection.subset);
                    if let Some(reason) = &row.download_issue { println!("  {reason}"); }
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

fn run_mesh(registry: Option<PathBuf>, action: MeshAction, json: bool) -> CliRes {
    let reg = MeshPeerRegistry::open(registry.unwrap_or_else(MeshPeerRegistry::default_path));
    match action {
        MeshAction::Status => {
            let peers = reg.display_peers().ctx("cloak mesh")?;
            let doc = json!({
                "registryPath": reg.path(),
                "peerCount": peers.len(),
                "enabledPeers": peers.iter().filter(|p| p.enabled).count(),
                "peers": peers,
            });
            Ok(emit_json_or(json, &doc, |_| println!("Cloak Mesh: {} paired peer(s) ({})", peers.len(), reg.path().display())))
        }
        MeshAction::Peers => {
            let peers = reg.display_peers().ctx("cloak mesh")?;
            Ok(emit_json_or(json, &peers, |l| for p in l { println!("  {} ({}) -> {}", p.id, p.name, p.base_url); }))
        }
        MeshAction::Pair { id, name, url, spki_pin, pubkey, hmac_secret, tailscale_host } => {
            let peer = reg.pair(MeshPeerConfig {
                id, name, base_url: url, spki_sha256_pin: spki_pin, ed25519_pubkey_hex: pubkey,
                hmac_secret_hex: hmac_secret, tailscale_host, enabled: true,
            }).ctx("cloak mesh pair")?.for_display();
            Ok(emit_json_or(json, &peer, |p| println!("Paired peer '{}' ({}) at {}.", p.id, p.name, p.base_url)))
        }
        MeshAction::Unpair { id } => {
            let removed = reg.unpair(&id).ctx("cloak mesh unpair")?;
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
            let q = block_on_current_thread("cloak bridge quote: runtime error", client.relay_quote(orig, dest, u, r, &atomic))?.map_err(|e| CliErr::fail(format!("cloak bridge quote: {}", e.message)))?;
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
            let fee_str = if policy_valid == Some(false) || !q.total_fee_usd().is_finite() {
                "invalid".to_owned()
            } else {
                format!("~${:.2}", q.total_fee_usd())
            };
            println!(
                "Live Quote:   {} {} → {} {} (fee {fee_str}, ETA ~{}s)",
                q.amount_in_formatted, q.amount_in_symbol, q.amount_out_formatted, q.amount_out_symbol, q.time_estimate_seconds
            );
            println!("Policy:       {}", policy_error.as_ref().map(|e| format!("BLOCKED ({e})")).unwrap_or_else(|| "OK".into()));
        } else {
            println!("Live Quote:   Pass --user 0x... (with cloak-sender available) to fetch live Relay pricing.");
        }
    }))
}

fn run_tor(action: TorAction) -> ExitCode {
    let TorAction::Status { data_dir: d, json } = action;
    let desktop = desktop_ipc::query_status(d.clone()).ok().flatten();
    let available = desktop.as_ref().filter(|s| !s.locked).map(|s| s.tor_available);
    let state = desktop.as_ref().map(|s| s.state());
    let tor_dir = data_dir(d).join("tor").to_string_lossy().into_owned();
    let bin = locate_tor_binary().map(|p| p.to_string_lossy().into_owned());
    let cover = CoverTrafficPolicy::embedded();
    let doc = json!({
        "desktopState": state, "torAvailable": available,
        "binaryFound": bin.is_some(), "binaryPath": bin,
        "coverTrafficLockedOnForZkapi": cover.locked_on_for_zkapi(),
        "coverTargetCount": cover.target_count(), "dataDir": tor_dir,
    });
    emit_json_or(json, &doc, |_| {
        let status = desktop.as_ref().map_or("unknown (Cloak unavailable)", |s| s.tor_label());
        println!("Tor:           {status}");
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
        println!("Cloak CLI:      {}\nPlatform:       {platform:?}\nExecutable:     {}\nBinary SHA-256: {}\nProfile:        {}\nFirewall:       {firewall}\nWorker Sandbox: {sandbox}\nAccount:        {acct_summary}\nTor:            {}\nFormal Proofs:  {} TLA+ models ({} configs) · {} OpenShell Z3 checks ({} unsupported) · {} Lean 4 theorems\nScope Note:     {}",
            env!("CARGO_PKG_VERSION"), exe_path.as_deref().unwrap_or("unknown"), exe_sha.as_deref().unwrap_or("unavailable"),
            profile.title(), if tor_found { "binary installed (not running)" } else { "not installed" },
            catalog.tla_model_count, catalog.tla_config_count, catalog.z3_evaluated_count, catalog.z3_unsupported_count, catalog.lean4_theorem_count, catalog.scope_disclaimer);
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

fn print_pqc_report(report: &PqcAuditReport) {
    let s = &report.summary;
    println!(
        "{} · {} ready · {} to upgrade · {} to check · {} bytes sent",
        report.target_label, s.quantum_ready, s.upgrade_recommended, s.manual_check, s.bytes_sent
    );
    for finding in &report.findings {
        let status = match finding.status {
            PqcStatus::UpgradeRecommended => "UPGRADE",
            PqcStatus::ManualCheck => "CHECK",
            PqcStatus::QuantumReady => "READY",
        };
        println!("[{status}] {} — {}", finding.title, finding.evidence);
        if !finding.verify_command.is_empty() {
            println!("  Verify with `{}`", finding.verify_command);
        }
    }
}

fn run_pqc(action: PqcAction, json: bool) -> CliRes {
    match action {
        PqcAction::Scan => Ok(emit_json_or(json, &pqc_audit::scan_machine(), print_pqc_report)),
        PqcAction::Repo { path } => {
            let report = pqc_audit::scan_repo(&path).map_err(|e| CliErr::fail(e.to_string()))?;
            Ok(emit_json_or(json, &report, print_pqc_report))
        }
        PqcAction::Guide { technology: None } => {
            Ok(emit_json_or(json, &pqc_audit::list_cookbooks(), |guides| {
                for guide in guides {
                    println!("{:<20}  {}", guide.technology, guide.title);
                }
            }))
        }
        PqcAction::Guide { technology: Some(tech) } => {
            let guide = pqc_audit::lookup_cookbook(&tech).ok_or_else(|| {
                CliErr::fail(format!("Unknown PQC guide '{tech}'. Run `cloak pqc guide` to list all."))
            })?;
            Ok(emit_json_or(json, &guide, |g| {
                println!("{}\n{}\n{} → {}", g.title, g.summary, g.problem_algorithm, g.solution_algorithm);
                for (i, step) in g.steps.iter().enumerate() {
                    println!("{}. {step}", i + 1);
                }
                println!("Verify with `{}`", g.verify_command);
                for warning in &g.quiet_failures {
                    println!("Watch out — {warning}");
                }
                for source in &g.sources {
                    println!("Source  {source}");
                }
            }))
        }
        PqcAction::Probe { host, port, config, via_tor, tor_proxy } => {
            if let Some(ref path) = config && !path.exists() {
                return Err(CliErr::fail(format!("Config file does not exist: {}", path.display())));
            }
            let cfg = CloakConfig::load_or_default(&config.unwrap_or_else(CloakConfig::default_path));
            let req = PqcTlsProbeRequest {
                host,
                port: Some(port),
                security_profile: cfg.security_profile(),
                offline_session_enforced: cfg.offline_session_enforced,
                via_tor: via_tor
                    || tor_proxy.is_some()
                    || cfg.security_profile() == SecurityProfile::AnonCloud,
                tor_socks_proxy: tor_proxy,
            };
            let result = pqc_audit::probe_tls_endpoint(&req).map_err(|e| CliErr::fail(e.to_string()))?;
            Ok(emit_json_or(json, &result, |r| println!("{}", r.summary)))
        }
    }
}

fn run_trust(action: TrustAction, json: bool) -> ExitCode {
    match action {
        TrustAction::Status { config } => run_trust_status(config, json),
        TrustAction::Verify { path } => {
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

fn run_record(action: RecordAction, json: bool) -> CliRes {
    match action {
        RecordAction::Verify { file, manifest } => {
            let check = job_record::check_file(&file, manifest.as_deref()).map_err(|e| CliErr::invalid(e.to_string()))?;
            let doc = RecordVerifyDocument { path: file.display().to_string(), strength: check.word(), key_id: check.key_id().map(str::to_owned), sentence: check.sentence() };
            let _ = emit_json_or(json, &doc, |d| {
                println!("{}", d.strength);
                if let Some(key_id) = &d.key_id { println!("Key  {key_id}"); }
                println!("{}", d.sentence);
            });
            Ok(if matches!(check, RecordCheck::Signed { .. } | RecordCheck::Pinned { .. }) { ExitCode::SUCCESS } else { ExitCode::from(2) })
        }
        RecordAction::Key { data_dir: d } => {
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

fn quote_systemd_arg(value: &str) -> String {
    let escaped: String = value.chars().fold(String::with_capacity(value.len()), |mut out, ch| {
        match ch { '\r' | '\n' | '\0' => out.push(' '), '\\' => out.push_str("\\\\"), '"' => out.push_str("\\\""), '%' => out.push_str("%%"), _ => out.push(ch) }
        out
    });
    format!("\"{escaped}\"")
}

fn render_systemd_unit(cloak_exe: &Path, port: u16, local_url: Option<&str>) -> String {
    let mut exec = format!("{} serve --port {port}", quote_systemd_arg(&cloak_exe.to_string_lossy()));
    if let Some(url) = local_url.map(str::trim).filter(|s| !s.is_empty()) {
        exec.push_str(&format!(" --local-url {}", quote_systemd_arg(url)));
    }
    format!(
        "[Unit]\nDescription=Regents Cloak — Local AI Privacy Gateway (127.0.0.1)\nDocumentation=https://github.com/regents-ai/cloak\nAfter=network.target\n\n\
         [Service]\nType=simple\nExecStart={exec}\nRestart=on-failure\nRestartSec=3\nNoNewPrivileges=yes\nRestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK\nUMask=0077\n\n\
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

fn run_service(action: ServiceAction, json: bool) -> CliRes {
    let unit_path = systemd_user_unit_path();
    let unit_str = unit_path.to_string_lossy().into_owned();
    let svc_doc = |act: &str, installed: bool, active: Option<&str>, note: Option<&str>| {
        json!({ "action": act, "installed": installed, "unitPath": unit_str, "activeState": active, "systemctlNote": note })
    };
    match action {
        ServiceAction::Install { port, local_url, no_enable } => {
            if let Some(ref url) = local_url && !cloak_door::is_loopback_url(url) {
                return Err(CliErr::invalid(format!("cloak service install: refusing non-loopback --local-url '{url}' (must be 127.0.0.1, localhost, or [::1])")));
            }
            let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("cloak"));
            storage::write_owner_only_atomically(&unit_path, render_systemd_unit(&exe, port, local_url.as_deref()).as_bytes())
                .map_err(|e| CliErr::fail(format!("cloak service install: failed writing {}: {e}", unit_path.display())))?;
            let note = if no_enable {
                "Skipped `systemctl --user enable --now` (--no-enable).".into()
            } else {
                let _ = try_systemctl_user(&["daemon-reload"]);
                match try_systemctl_user(&["enable", "--now", "cloakd.service"]) {
                    Some(Ok(_)) => "Enabled and started cloakd.service via systemd --user.".into(),
                    Some(Err(m)) => format!("Unit written, but `systemctl --user enable --now cloakd.service` did not complete: {m}"),
                    None => "Unit file written (run `systemctl --user daemon-reload && systemctl --user enable --now cloakd.service` on a systemd Linux host).".into(),
                }
            };
            Ok(emit_json_or(json, &svc_doc("install", true, None, Some(&note)), |_| println!("Installed systemd user unit: {unit_str}\n{note}")))
        }
        ServiceAction::Status => {
            let active = match try_systemctl_user(&["is-active", "cloakd.service"]) { Some(Ok(s) | Err(s)) if !s.is_empty() => Some(s), _ => None };
            let installed = unit_path.is_file();
            Ok(emit_json_or(json, &svc_doc("status", installed, active.as_deref(), None), |_| {
                println!("Unit file:    {unit_str} ({})", if installed { "installed" } else { "not installed" });
                if let Some(ref s) = active { println!("systemd user: {s}"); }
            }))
        }
        ServiceAction::Uninstall { no_disable } => {
            let note = if no_disable {
                Some("Skipped `systemctl --user disable --now` (--no-disable).".into())
            } else {
                let res = try_systemctl_user(&["disable", "--now", "cloakd.service"]);
                let _ = try_systemctl_user(&["daemon-reload"]);
                match res { Some(Ok(_)) => Some("Stopped and disabled cloakd.service.".into()), Some(Err(m)) => Some(format!("systemctl disable note: {m}")), None => None }
            };
            let removed = unit_path.exists().then(|| {
                fs::remove_file(&unit_path).map_err(|e| CliErr::fail(format!("cloak service uninstall: failed removing {}: {e}", unit_path.display())))
            }).transpose()?.is_some();
            let note = note.unwrap_or_else(|| if removed { "Removed cloakd.service." } else { "cloakd.service was not installed." }.into());
            Ok(emit_json_or(json, &svc_doc("uninstall", false, None, Some(&note)), |_| {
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
        if storage::unix_socket_owned_by_self(&sock) && let Ok(mut s) = UnixStream::connect(&sock) {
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

fn append_bounded(out: &mut Vec<u8>, seg: &[u8], max_bytes: usize, oversized: &mut bool) {
    if *oversized { return; }
    if out.len().saturating_add(seg.len()) > max_bytes.saturating_add(1) {
        *oversized = true;
        out.clear();
    } else {
        out.extend_from_slice(seg);
    }
}

fn read_bounded_line<R: BufRead>(reader: &mut R, out: &mut Vec<u8>, max_bytes: usize) -> BoundedLine {
    out.clear();
    let (mut oversized, mut read_any) = (false, false);
    loop {
        let buf = match reader.fill_buf() {
            Ok([]) => break,
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return BoundedLine::Eof,
        };
        read_any = true;
        if let Some(nl) = buf.iter().position(|&b| b == b'\n') {
            append_bounded(out, &buf[..nl], max_bytes, &mut oversized);
            if !oversized {
                if out.ends_with(b"\r") { out.pop(); }
                if out.len() > max_bytes { oversized = true; out.clear(); }
            }
            reader.consume(nl + 1);
            return if oversized { BoundedLine::Oversized } else { BoundedLine::Ok };
        }
        let len = buf.len();
        append_bounded(out, buf, max_bytes, &mut oversized);
        reader.consume(len);
    }
    if !read_any { return BoundedLine::Eof; }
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

fn run_pearl(d: Option<PathBuf>, as_json: bool, action: PearlAction) -> CliRes {
    let dir = data_dir(d);
    let cfg = CloakConfig::load_or_default(&dir.join("config.json"));
    let ctx = cloak_core::PearlMcpDispatchContext {
        data_dir: &dir,
        security_profile: cfg.security_profile(),
        has_api_key: cloak_core::has_stored_pearl_api_key(&dir),
        is_remote_lease: false,
        offline_session_enforced: cfg.offline_session_enforced,
        tor_running: false,
    };
    if let PearlAction::Preview { model, system, prompt } = action {
        let mut st = cloak_core::load_pearl_state(&dir);
        st.profile.via_tor = cfg.pearl_tor;
        let preview = cloak_core::preview_pearl_egress(
            &st,
            model.as_deref(),
            &system,
            &prompt,
            &cfg.privacy_shield_policy(),
        );
        let val = serde_json::to_value(&preview).unwrap_or_else(|_| json!({}));
        if as_json {
            println!("{}", serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".into()));
        } else {
            let status = if preview.allowed { "allowed" } else { "blocked" };
            println!(
                "Pearl Preview ({status}) · {} · {} · {} masked · Local AI $0.00",
                preview.residency_host, preview.transport_label, preview.masked_pii_count
            );
        }
        return Ok(ExitCode::SUCCESS);
    }
    let (tool, args) = match action {
        PearlAction::Status => ("cloak_pearl_status", json!({})),
        PearlAction::Models { query } => ("cloak_pearl_list_models", json!({ "query": query.unwrap_or_default() })),
        PearlAction::ValidateJson { schema, candidate } => {
            let s_val: serde_json::Value = serde_json::from_str(&schema).map_err(|e| format!("Invalid schema JSON: {e}"))?;
            ("cloak_pearl_validate_json", json!({ "schema": s_val, "candidate": candidate }))
        }
        PearlAction::Receipts { limit } => ("cloak_pearl_audit_receipts", json!({ "limit": limit })),
        PearlAction::Preview { .. } => unreachable!(),
    };
    let res = cloak_core::dispatch_pearl_mcp_tool(&ctx, tool, &args).map_err(|e| e.to_string())?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into()));
    } else if let Some(notice) = res.get("storePromptsNotice").and_then(serde_json::Value::as_str) {
        let host = res.get("resolvedBaseUrl").and_then(serde_json::Value::as_str).unwrap_or("unconfigured");
        let models = res.get("cachedModelCount").and_then(serde_json::Value::as_u64).unwrap_or(0);
        let state_label = res.pointer("/readiness/state").and_then(serde_json::Value::as_str).unwrap_or("unknown");
        println!("Pearl Inference Platform ({host}) · {models} cached models · status: {state_label} · {notice}");
        if state_label != "ready" && let Some(next) = res.pointer("/readiness/nextStep").and_then(serde_json::Value::as_str) {
            println!("Next step: {next}");
        }
    } else {
        println!("{}", serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into()));
    }
    Ok(ExitCode::SUCCESS)
}

fn run_home(d: Option<PathBuf>, action: HomeAction, json_mode: bool) -> CliRes {
    let dir = data_dir(d);
    let now = chrono::Utc::now();
    let cfg = CloakConfig::load_or_default(&dir.join("config.json"));
    let owner = cloak_core::Principal {
        principal_id: uuid::Uuid::nil(),
        kind: cloak_core::PrincipalKind::Owner,
        label: "Owner (CLI)".into(),
        parent_principal_id: None,
        harness_id: None,
    };
    match action {
        HomeAction::Status => {
            let live = cloak_core::PolicyEpochStore::open(&dir).current(now).ctx("cloak home status")?;
            let packs = cloak_core::ProjectContextPackStore::open(&dir).ctx("cloak home status")?.list_packs().ctx("cloak home status")?;
            let proposals = cloak_core::ProjectContextPackStore::open(&dir).ctx("cloak home status")?.list_proposals().ctx("cloak home status")?;
            let jobs = cloak_core::JobJournal::open(&dir).ctx("cloak home status")?.list().ctx("cloak home status")?;
            let receipts = cloak_core::ExecutionReceiptRecord::list_verified(&dir, 50).ctx("cloak home status")?;
            let pending = proposals.iter().filter(|p| p.status == cloak_core::ProposalStatus::Pending).count();
            let stale = proposals.iter().filter(|p| p.status == cloak_core::ProposalStatus::Stale).count();
            let verified_receipts = receipts.iter().filter(|r| r.verified).count();
            let out = json!({
                "policy": live,
                "packCount": packs.len(),
                "pendingProposalCount": pending,
                "staleProposalCount": stale,
                "jobCount": jobs.len(),
                "verifiedReceiptCount": verified_receipts,
                "invalidReceiptCount": receipts.len().saturating_sub(verified_receipts),
            });
            Ok(emit_json_or(json_mode, &out, |_| {
                let ep = live.as_ref().map(|s| format!("#{} ({})", s.policy_epoch, &s.posture_hash[..s.posture_hash.len().min(20)])).unwrap_or_else(|| "uninitialized".into());
                println!("Personal Agent Home · PolicyEpoch {ep}");
                println!("  Context packs: {} | Proposals: {} pending, {} stale | Jobs: {} | Receipts: {}/{} verified", packs.len(), pending, stale, jobs.len(), verified_receipts, receipts.len());
            }))
        }
        HomeAction::Packs => {
            let packs = cloak_core::ProjectContextPackStore::open(&dir).ctx("cloak home packs")?.list_packs().ctx("cloak home packs")?;
            Ok(emit_json_or(json_mode, &packs, |list| {
                println!("Project Context Packs ({}):", list.len());
                for p in list {
                    println!("  {} · {} (v{}, {} handoffs, {} folders)", p.project_id, p.name, p.pack_version, p.handoff_artifacts.len(), p.approved_folders.len());
                }
            }))
        }
        HomeAction::Proposals { all_domains } => {
            if all_domains {
                let epoch = cloak_core::PolicyEpochStore::open(&dir).current(now).ok().flatten().map(|s| s.policy_epoch).unwrap_or(0);
                let snap = cloak_core::collect_pending_proposals(&dir, cfg.security_profile(), cfg.offline_session_enforced, epoch);
                Ok(emit_json_or(json_mode, &snap, |s| {
                    println!("Cross-Sphere Proposals (epoch #{}, {} pending, {} stale):", s.policy_epoch, s.pending_count, s.stale_count);
                    for i in &s.items {
                        println!("  [{}] ({:?}) {}: {}", i.id, i.status, i.domain_title, i.title);
                    }
                }))
            } else {
                let props = cloak_core::ProjectContextPackStore::open(&dir).ctx("cloak home proposals")?.list_proposals().ctx("cloak home proposals")?;
                Ok(emit_json_or(json_mode, &props, |list| {
                    println!("Agent Home Proposals ({}):", list.len());
                    for p in list {
                        println!("  {} [{:?}] epoch={} hash={} — {}", p.proposal_id, p.status, p.policy_epoch, &p.proposal_hash[..p.proposal_hash.len().min(22)], p.plain_english_summary);
                    }
                }))
            }
        }
        HomeAction::Draft { proposal_id } => {
            let pid = parse_uuid_arg(&proposal_id, "proposal_id")?;
            let preview = cloak_core::ProjectContextPackStore::open(&dir).ctx("cloak home draft")?.inspect_staged_handoff(pid).ctx("cloak home draft")?;
            Ok(emit_json_or(json_mode, &preview, |p| {
                println!("Staged Handoff {} (SHA-256 verified: {}, proposer: {})", p.proposal.proposal_id, p.verified, p.proposer.label);
                println!("  Title: {} | Epoch: #{} | Hash: {}", p.title, p.proposal.policy_epoch, p.proposal.proposal_hash);
                println!("---\n{}", p.content);
            }))
        }
        HomeAction::Approve { proposal_id, proposal_hash, epoch } => {
            let pid = parse_uuid_arg(&proposal_id, "proposal_id")?;
            let live = cloak_core::PolicyEpochStore::open(&dir)
                .current(now)
                .ctx("cloak home approve")?
                .ok_or_else(|| CliErr::fail("cloak home approve: no persisted PolicyEpoch snapshot found; sync posture before approving."))?;
            if live.policy_epoch != epoch {
                return Err(CliErr::fail(format!("cloak home approve: --epoch {epoch} does not match live persisted PolicyEpoch #{}. Re-inspect before approving.", live.policy_epoch)));
            }
            let outcome = cloak_core::ProjectContextPackStore::open(&dir)
                .ctx("cloak home approve")?
                .approve_staged_handoff_proposal(pid, &proposal_hash, &owner, &live, now)
                .ctx("cloak home approve")?;
            Ok(emit_json_or(json_mode, &outcome, |o| {
                println!("Approved & saved handoff {} (0600, sha256:{}) · receipt {}", o.artifact.file_name, &o.artifact.sha256[..o.artifact.sha256.len().min(16)], o.receipt.payload.receipt_id);
            }))
        }
        HomeAction::Deny { proposal_id, reason } => {
            let pid = parse_uuid_arg(&proposal_id, "proposal_id")?;
            let denied = cloak_core::ProjectContextPackStore::open(&dir)
                .ctx("cloak home deny")?
                .deny_proposal(pid, &owner, reason.as_deref())
                .ctx("cloak home deny")?;
            Ok(emit_json_or(json_mode, &denied, |p| println!("Denied proposal {}.", p.proposal_id)))
        }
        HomeAction::Jobs => {
            let jobs = cloak_core::JobJournal::open(&dir).ctx("cloak home jobs")?.list().ctx("cloak home jobs")?;
            Ok(emit_json_or(json_mode, &jobs, |list| {
                println!("Durable Jobs ({}):", list.len());
                for j in list {
                    println!("  {} [{:?}] {} (updated {})", j.job_id, j.state, j.op_id, j.updated_at.to_rfc3339());
                }
            }))
        }
        HomeAction::Receipts { limit } => {
            let receipts = cloak_core::ExecutionReceiptRecord::list_verified(&dir, limit).ctx("cloak home receipts")?;
            Ok(emit_json_or(json_mode, &receipts, |list| {
                println!("Signed Execution Receipts ({}):", list.len());
                for r in list {
                    println!("  {} [{}] {} epoch={} key={}", r.receipt.payload.receipt_id, if r.verified { "VERIFIED" } else { "INVALID" }, r.receipt.payload.op_id, r.receipt.payload.policy_epoch, &r.receipt.signer_key_id[..r.receipt.signer_key_id.len().min(12)]);
                }
            }))
        }
    }
}

fn run_profile(d: Option<PathBuf>, action: ProfileAction, json: bool) -> CliRes {
    let mut store = AiProfileStore::open(&data_dir(d));
    match action {
        ProfileAction::List => Ok(emit_json_or(json, &store.snapshot(), |s| {
            println!("Portable AI Profile: {} entries ({} categories enabled)", s.entries.len(), s.enabled_categories.len());
            for e in &s.entries { println!("  [{}] ({:?}) {}: {}", e.id, e.status, e.category.title(), e.text); }
        })),
        ProfileAction::Add { category, text } => {
            let cat = parse_ai_profile_category(&category).ok_or_else(|| format!("Unknown category '{category}'. Expected about_me, how_i_work, my_projects, what_ive_learned, or my_instructions."))?;
            let entry = store.add_manual_entry(cat, text).ctx("Error")?;
            Ok(emit_json_or(json, &entry, |e| println!("Added approved entry {} ({})", e.id, cat.title())))
        }
        ProfileAction::Approve { id } => {
            let entry = store.approve_entry(parse_uuid_arg(&id, "")?).ctx("Error")?;
            Ok(emit_json_or(json, &entry, |e| println!("Approved profile entry {}.", e.id)))
        }
        ProfileAction::Delete { id } => {
            let uuid = parse_uuid_arg(&id, "")?;
            store.delete_entry(uuid).ctx("Error")?;
            Ok(emit_json_or(json, &json!({ "deleted": true, "id": uuid }), |_| println!("Deleted profile entry {uuid}.")))
        }
        ProfileAction::Import { path } => {
            let raw = fs::read(&path).map_err(|_| format!("Could not read import file: {}", path.display()))?;
            let label = path.file_name().and_then(|n| n.to_str()).unwrap_or("import");
            let staged = store.import_external_bytes(&raw, label).ctx("Import failed")?;
            Ok(emit_json_or(json, &json!({ "stagedCount": staged.len(), "entries": staged }), |_| {
                println!("Staged {} pending candidate(s) into the Portable AI Profile Review Queue.", staged.len());
            }))
        }
        ProfileAction::Export => {
            if json { println!("{}", store.export_json().ctx("Export failed")?); } else { print!("{}", store.export_markdown()); }
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn run_inbox(d: Option<PathBuf>, action: InboxAction, json: bool) -> CliRes {
    let dir = data_dir(d);
    let mut store = PrivateInboxStore::open(&dir);
    match action {
        InboxAction::List => Ok(emit_json_or(json, &store.list(), |items| {
            println!("Private Inbox: {} item(s)", items.len());
            for i in items { println!("  [{}] ({:?}) {}", i.id, i.status, i.title); }
        })),
        InboxAction::Capture { title, body } => {
            let item = store.add_item(title, body, PrivateInboxSource::Note, None).ctx("Capture failed")?;
            Ok(emit_json_or(json, &item, |i| println!("Captured Private Inbox item {} ({}).", i.id, i.title)))
        }
        InboxAction::ImportFile { path } => {
            let label = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
            let title = path.file_stem().and_then(|n| n.to_str()).map(ToString::to_string);
            let content = fs::read_to_string(&path).map_err(|_| format!("Could not read text file: {}", path.display()))?;
            let item = store.add_item(title, content, PrivateInboxSource::File, Some(label)).ctx("Refused file import")?;
            Ok(emit_json_or(json, &item, |i| println!("Imported {} into Private Inbox ({}).", path.display(), i.id)))
        }
        InboxAction::TriageProfile { id, category } => {
            let uuid = parse_uuid_arg(&id, "")?;
            let cat = parse_ai_profile_category(&category).ok_or_else(|| format!("Unknown category '{category}'."))?;
            let item = store.get(uuid).cloned().ok_or_else(|| format!("Private Inbox item {uuid} not found."))?;
            let entry = AiProfileStore::open(&dir).stage_candidate(cat, item.content, "private_inbox").ctx("Triage failed")?;
            let _ = store.record_promotion(uuid, &format!("AI Profile ({})", cat.title()));
            Ok(emit_json_or(json, &entry, |e| println!("Staged inbox item {uuid} into AI Profile Review Queue ({}).", e.id)))
        }
        InboxAction::Delete { id } => {
            let uuid = parse_uuid_arg(&id, "")?;
            store.delete(uuid).ctx("Error")?;
            Ok(emit_json_or(json, &json!({ "deleted": true, "id": uuid }), |_| println!("Deleted Private Inbox item {uuid}.")))
        }
    }
}

fn run_permissions(d: Option<PathBuf>, action: PermissionsAction, json: bool) -> CliRes {
    let mut center = PermissionCenter::open(&data_dir(d));
    let now = chrono::Utc::now();
    match action {
        PermissionsAction::List => Ok(emit_json_or(json, &center.list_active_grants(now), |grants| {
            println!("Active permission grants: {}", grants.len());
            for g in grants { println!("  [{}] {} -> {} ({:?})", g.id, g.app_name, g.scope.as_str(), g.duration); }
        })),
        PermissionsAction::Grant { app_id, app_name, scope, duration, output_folder, budget_usd } => {
            let app_uuid = parse_uuid_arg(&app_id, "app ")?;
            let parsed_scope = ContextPermissionScope::parse(&scope).ok_or_else(|| format!("Unknown permission scope '{scope}'."))?;
            let parsed_duration = parse_permission_duration(&duration).ok_or_else(|| format!("Unknown duration '{duration}'. Expected once, one_hour, or until_revoked."))?;
            let budget_micro = budget_usd.map(|raw| parse_usd_to_micro(&raw).filter(|&v| v > 0).ok_or_else(|| format!("Invalid --budget-usd value '{raw}'."))).transpose()?;
            let grant = center.grant_with_options(app_uuid, app_name, parsed_scope, parsed_duration, Vec::new(), output_folder, budget_micro, now).ctx("Grant refused")?;
            Ok(emit_json_or(json, &grant, |g| println!("Granted {} to {} ({:?}, id={}).", g.scope.as_str(), g.app_name, g.duration, g.id)))
        }
        PermissionsAction::Revoke { grant_id } => {
            let uuid = parse_uuid_arg(&grant_id, "grant ")?;
            let revoked = center.revoke(uuid);
            let _ = emit_json_or(json, &json!({ "revoked": revoked, "grantId": uuid }), |_| {
                if revoked { println!("Revoked permission grant {uuid}."); } else { eprintln!("Permission grant {uuid} not found."); }
            });
            Ok(if revoked { ExitCode::SUCCESS } else { ExitCode::FAILURE })
        }
        PermissionsAction::Audit => Ok(emit_json_or(json, &center.list_audit(), |entries| {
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
    let emit = |v: serde_json::Value| { println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()); Ok(ExitCode::SUCCESS) };
    fn val<T: Serialize>(t: &T) -> Result<serde_json::Value, CliErr> { serde_json::to_value(t).ctx("serialize") }
    match action {
        TaskmarketAction::Snapshot => emit(val(&c.snapshot())?),
        TaskmarketAction::Browse { status, mode, tags, q, limit, chain_id } => {
            let f = TaskFilter { chain_id: chain_id.or(Some(c.config.chain_id)), status, mode, limit, tags, q, ..Default::default() };
            let auth = c.resolve_read_auth(None);
            let raw = block_on_current_thread("cloak taskmarket runtime", c.build_adapter(0).ctx("browse")?.list_tasks(&f, auth.as_ref()))?.ctx("browse")?;
            let tasks = parse_rich_task_list(&raw, chrono::Utc::now());
            emit(json!({ "count": tasks.len(), "tasks": tasks }))
        }
        TaskmarketAction::Inspect { task_id } => {
            let auth = c.resolve_read_auth(None);
            let raw = block_on_current_thread("cloak taskmarket runtime", c.build_adapter(0).ctx("inspect")?.get_task(&task_id, auth.as_ref()))?.ctx("inspect")?;
            emit(val(&parse_rich_task_detail(&raw, chrono::Utc::now()))?)
        }
        TaskmarketAction::Workspace { task_id, brief_file } => {
            let auth = c.resolve_read_auth(None);
            let raw: serde_json::Value = match brief_file {
                Some(p) => serde_json::from_slice(&fs::read(&p).ctx("read brief")?).ctx("parse brief")?,
                None => block_on_current_thread("cloak taskmarket runtime", c.build_adapter(0).ctx("workspace")?.get_task(&task_id, auth.as_ref()))?.ctx("workspace")?,
            };
            emit(val(&c.create_isolated_workspace(&parse_rich_task_detail(&raw, chrono::Utc::now())).ctx("workspace")?)?)
        }
        TaskmarketAction::Stage { task_id, file, name, mime, role, checks_json } => {
            let fname = name.or_else(|| file.file_name().and_then(|n| n.to_str()).map(str::to_string)).unwrap_or_else(|| "artifact.bin".into());
            let checks: Vec<TaskCheckSpec> = match checks_json { Some(s) => serde_json::from_str(&s).ctx("checks-json")?, None => Vec::new() };
            emit(val(&c.stage_artifact(&task_id, &file, &fname, &mime, &role, &checks).ctx("stage")?)?)
        }
        TaskmarketAction::Propose { kind, task_id, worker_address, submission_id, artifact_id, body_json, escrow_micro_usd, fee_ceiling_micro_usd } => {
            let k: OpKind = serde_json::from_value(json!(kind)).map_err(|_| CliErr::invalid(format!("invalid --kind '{kind}'")))?;
            let body: serde_json::Value = serde_json::from_str(&body_json).ctx("body-json")?;
            emit(val(&c.prepare_op(PrepareOpRequest { kind: k, task_id, worker_address, submission_id, artifact_id, artifact_ids: Vec::new(), body, escrow_micro_usd, fee_ceiling_micro_usd }).ctx("propose")?)?)
        }
        TaskmarketAction::Retry { op_id } => {
            let id = parse_uuid_arg(&op_id, "op ")?;
            let adp = c.build_adapter(c.journal.get(id).map(|o| o.approved_max_micro_usd).unwrap_or(0)).ctx("retry")?;
            emit(val(&block_on_current_thread("cloak taskmarket runtime", c.resume_operation(id, adp.as_ref(), None))?.ctx("retry")?)?)
        }
        TaskmarketAction::Cancel { op_id } => {
            let id = parse_uuid_arg(&op_id, "op ")?;
            emit(val(&c.cancel_op(id).ctx("cancel")?)?)
        }
        TaskmarketAction::ActionQueue { limit } => {
            let adp = c.build_adapter(0).ctx("action-queue")?;
            emit(block_on_current_thread("cloak taskmarket runtime", c.get_action_queue(adp.as_ref(), limit, None, None))?.ctx("action-queue")?)
        }
        TaskmarketAction::Events { task_ids } => {
            let adp = c.build_adapter(0).ctx("events")?;
            let added = block_on_current_thread("cloak taskmarket runtime", c.poll_events(adp.as_ref(), &task_ids, None))?.ctx("events")?;
            emit(json!({ "added": added, "totalEvents": c.event_feed.events.len() }))
        }
        TaskmarketAction::Recommend { task_id, category, tags, description, ram_gib } => {
            let auth = c.resolve_read_auth(None);
            let raw = match task_id {
                Some(tid) => block_on_current_thread("cloak taskmarket runtime", c.build_adapter(0).ctx("recommend")?.get_task(&tid, auth.as_ref()))?.ctx("recommend")?,
                None => json!({ "id": "local-query", "category": category, "tags": parse_csv_list(&tags), "description": description.unwrap_or_default() }),
            };
            let installed: Vec<String> = scan_installed_models(&default_models_dir(&dir), None).unwrap_or_default().into_iter().filter(|m| m.installed).map(|m| m.spec.id).collect();
            emit(val(&recommend_model_for_task(&parse_rich_task_detail(&raw, chrono::Utc::now()), ram_gib.or_else(detect_system_memory_gib).unwrap_or(16), &installed))?)
        }
        TaskmarketAction::Playbook { category, tags, limit } => emit(json!({
            "playbookCount": c.playbook.len(), "leaderboard": c.model_leaderboard(),
            "matches": category.as_deref().map(|cat| c.match_playbook_examples(cat, &parse_csv_list(&tags), limit)), "entries": c.playbook
        })),
        TaskmarketAction::ExportLora { output } => emit(json!({ "outputPath": output, "exportedCount": c.export_lora_training_jsonl(&output).ctx("export-lora")? })),
        TaskmarketAction::Wallet { action } => match action {
            TaskmarketWalletAction::Status => emit(val(&c.wallet_status())?),
            TaskmarketWalletAction::Create { backup, passphrase_env } => {
                use std::io::IsTerminal;
                let Some(destination) = backup else {
                    let current = c.wallet_status();
                    if current.address_matches_vault {
                        return emit(val(&current)?);
                    }
                    return Err(CliErr::invalid("Choose --backup <FILE.cloakvault> before creating a wallet."));
                };
                if passphrase_env.is_none() && io::stdin().is_terminal() {
                    return Err(CliErr::invalid("Pipe the backup passphrase or specify --passphrase-env <NAME>."));
                }
                let backup = cloak_core::credentials::NewWalletBackup {
                    destination,
                    passphrase: read_passphrase(passphrase_env.as_deref()).ctx("wallet backup")?.into(),
                };
                emit(val(&c.create_wallet_with_backup(backup).ctx("wallet create")?)?)
            }
        },
        TaskmarketAction::Submissions { task_id, manifest } => {
            let out = match manifest {
                Some(sid) => block_on_current_thread("cloak taskmarket runtime", c.inspect_submission_manifest(&task_id, &sid, None))?.ctx("manifest")?,
                None => block_on_current_thread("cloak taskmarket runtime", c.list_submissions_and_verify(&task_id, None))?.ctx("submissions")?,
            };
            emit(out)
        }
        TaskmarketAction::OpStatus { op_id } => {
            let id = parse_uuid_arg(&op_id, "op ")?;
            let op = c.journal.get(id).cloned().ok_or_else(|| CliErr::fail(format!("Operation {id} not found")))?;
            emit(val(&op)?)
        }
        TaskmarketAction::LegalStatus => {
            let adp = c.build_adapter(0).ctx("legal-status")?;
            emit(val(&block_on_current_thread("cloak taskmarket runtime", c.get_legal_status(adp.as_ref()))?.ctx("legal-status")?)?)
        }
        TaskmarketAction::AgentConfig { port } => emit(cloak_core::taskmarket_agent_config_snippet(port)),
    }
}

#[derive(Debug, Args)]
struct SiwaNetArgs {
    #[arg(long, default_value = "privateCloud")]
    profile: String,
    #[arg(long, default_value = cloak_core::DEFAULT_SIWA_BROKER_URL)]
    broker_url: String,
    #[arg(long, default_value = cloak_core::DEFAULT_REGENTS_SERVICE_URL)]
    regents_url: String,
}

#[derive(Debug, Subcommand)]
enum SiwaAction {
    /// Create a dedicated local SIWA secp256k1 identity sealed in Cloak (works offline).
    Create {
        name: String,
        #[arg(long, default_value_t = cloak_core::DEFAULT_SIWA_CHAIN_ID)]
        chain_id: u64,
    },
    /// List Cloak-managed SIWA agent identities and custody labels.
    List,
    /// Pause local signing for an agent identity on this device.
    Pause { agent_id: String },
    /// Resume local signing for a paused agent identity.
    Resume { agent_id: String },
    /// Permanently revoke a local SIWA agent identity and erase its sealed key.
    Revoke { agent_id: String },
    /// Pair a Cloak SIWA agent with your Regents account using a one-time pairing code (All modes only).
    Pair {
        agent_id: String,
        #[arg(long)]
        code: String,
        #[command(flatten)]
        net: SiwaNetArgs,
    },
    /// Stage a scoped SIWA action grant proposal for owner biometric approval in desktop Cloak (propose-only; never self-grants from CLI).
    #[command(alias = "propose-grant")]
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
        #[arg(long)]
        audience: Option<String>,
        #[arg(long)]
        origin: Option<String>,
    },
    /// List pending and resolved SIWA grant proposals awaiting owner approval.
    Proposals {
        #[arg(long)]
        agent_id: Option<String>,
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
        #[command(flatten)]
        net: SiwaNetArgs,
    },
    /// Read secret-free SIWA signing & refusal audit entries.
    Audit {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
}

fn parse_grant_caller(caller_app: Option<String>) -> Result<GrantCaller, CliErr> {
    match caller_app {
        Some(raw) => Ok(GrantCaller::App(parse_uuid_arg(&raw, "caller-app ")?)),
        None => Ok(GrantCaller::NativeChat),
    }
}

fn run_siwa(dir: Option<PathBuf>, action: SiwaAction, json: bool) -> CliRes {
    let base = data_dir(dir);
    let open_net = |net: SiwaNetArgs| -> Result<(SiwaIdentityManager, SecurityProfile), CliErr> {
        let prof = parse_profile(&net.profile).ok_or_else(|| CliErr::fail(format!("Invalid --profile '{}'", net.profile)))?;
        let mgr = SiwaIdentityManager::open(
            &base,
            SiwaEndpointConfig { broker_url: net.broker_url, regents_url: net.regents_url, allow_loopback_http: false },
        );
        Ok((mgr, prof))
    };
    let default_mgr = || SiwaIdentityManager::open(&base, SiwaEndpointConfig::default());

    match action {
        SiwaAction::Create { name, chain_id } => {
            let rec = default_mgr().create_identity(name, Some(chain_id)).ctx("cloak siwa create")?;
            Ok(emit_json_or(json, &rec, |r| {
                println!("Created SIWA identity {} ({})\n  Subject: {}\n  Custody: {}", r.name, r.agent_id, r.subject, r.custody_label);
            }))
        }
        SiwaAction::List => {
            let list = default_mgr().list_identities().ctx("cloak siwa list")?;
            Ok(emit_json_or(json, &list, |items| {
                if items.is_empty() { println!("No Cloak SIWA agent identities created yet."); }
                for a in items {
                    println!("{}  {}  [{:?}]  {}\n  Custody: {}", a.agent_id, a.subject, a.status, a.name, a.custody_label);
                }
            }))
        }
        SiwaAction::Pause { ref agent_id } | SiwaAction::Resume { ref agent_id } | SiwaAction::Revoke { ref agent_id } => {
            let id = parse_uuid_arg(agent_id, "agent ")?;
            let (rec, msg) = match action {
                SiwaAction::Pause { .. } => (default_mgr().pause_identity(id).ctx("cloak siwa pause")?, "Paused local SIWA signing for"),
                SiwaAction::Resume { .. } => (default_mgr().resume_identity(id).ctx("cloak siwa resume")?, "Resumed local SIWA signing for"),
                _ => (default_mgr().revoke_identity(id).ctx("cloak siwa revoke")?, "Revoked SIWA identity"),
            };
            let suffix = if msg.starts_with("Revoked") { " and erased local key" } else { "" };
            Ok(emit_json_or(json, &rec, |r| println!("{msg} {} ({}){suffix}", r.name, r.agent_id)))
        }
        SiwaAction::Pair { agent_id, code, net } => {
            let id = parse_uuid_arg(&agent_id, "agent ")?;
            let (mgr, prof) = open_net(net)?;
            let rec = block_on_current_thread("cloak siwa runtime", mgr.pair_with_regents(id, &code, prof))?.ctx("cloak siwa pair")?;
            Ok(emit_json_or(json, &rec, |r| println!("Paired {} ({}) with Regents account", r.name, r.subject)))
        }
        SiwaAction::Grant {
            agent_id,
            actions,
            caller_app,
            max_calls,
            ttl_minutes,
            task,
            audience,
            origin,
        } => {
            let id = parse_uuid_arg(&agent_id, "agent ")?;
            let caller = parse_grant_caller(caller_app)?;
            let parsed: Vec<SiwaServiceAction> = actions.split(',').map(str::trim).filter(|s| !s.is_empty())
                .map(|p| SiwaServiceAction::parse(p).ok_or_else(|| CliErr::fail(format!("Unknown typed SIWA action '{p}'"))))
                .collect::<Result<_, _>>()?;
            let resolved_aud = match audience.as_deref() {
                Some(aud) => aud,
                None => SiwaServiceAction::default_audience(&parsed)
                    .ok_or_else(|| CliErr::fail("--audience is required for mcp_tool_call grants"))?,
            };
            let origins = origin.into_iter().collect();
            let proposal = default_mgr()
                .propose_action_grant(id, caller, resolved_aud, origins, parsed, max_calls, Some(ttl_minutes), task)
                .ctx("cloak siwa grant")?;
            Ok(emit_json_or(json, &proposal, |p| {
                println!(
                    "Staged SIWA grant proposal {} (pending owner approval in Cloak Personal Agent Home; max_calls={}, actions={:?})",
                    p.proposal_id, p.max_calls, p.allowed_actions
                );
            }))
        }
        SiwaAction::Proposals { agent_id } => {
            let filter = agent_id.as_deref().map(|raw| parse_uuid_arg(raw, "agent ")).transpose()?;
            let proposals = default_mgr().list_grant_proposals(filter).ctx("cloak siwa proposals")?;
            Ok(emit_json_or(json, &proposals, |items| {
                if items.is_empty() { println!("No SIWA grant proposals recorded."); }
                for p in items {
                    println!("{}  agent={}  [{:?}]  epoch={}  actions={:?}", p.proposal_id, p.agent_id, p.status, p.policy_epoch, p.allowed_actions);
                }
            }))
        }
        SiwaAction::Exec { agent_id, grant, action, caller_app, body_json, net } => {
            let (aid, gid) = (parse_uuid_arg(&agent_id, "agent ")?, parse_uuid_arg(&grant, "grant ")?);
            let caller = parse_grant_caller(caller_app)?;
            let act = SiwaServiceAction::parse(&action).ok_or_else(|| CliErr::fail(format!("Unknown typed SIWA action '{action}'")))?;
            let body = body_json.map(|raw| serde_json::from_str::<serde_json::Value>(&raw).map_err(|e| CliErr::fail(format!("Invalid --body-json: {e}")))).transpose()?;
            let (mgr, prof) = open_net(net)?;
            let res = block_on_current_thread("cloak siwa runtime", mgr.execute_typed_action(aid, gid, caller, act, body.as_ref(), prof))?
                .ctx("cloak siwa exec")?;
            Ok(emit_json_or(json, &res, |r| {
                println!("Executed {} ({} {}) -> HTTP {} (remaining calls: {})", r.action.as_str(), r.method, r.url, r.http_status, r.remaining_calls);
            }))
        }
        SiwaAction::Audit { limit } => {
            let entries = default_mgr().read_audit_log(limit).ctx("cloak siwa audit")?;
            Ok(emit_json_or(json, &entries, |items| {
                if items.is_empty() { println!("No SIWA audit entries recorded yet."); }
                for e in items {
                    println!("[{}] {}  {}  decision={}  {}", e.recorded_at.to_rfc3339(), e.action, e.subject, e.decision, e.summary);
                }
            }))
        }
    }
}

fn load_bench_envelope_file(path: &Path) -> Result<BenchEnvelope, CliErr> {
    let bytes = fs::read(path)
        .map_err(|e| CliErr::fail(format!("cloak bench: failed reading {}: {e}", path.display())))?;
    serde_json::from_slice(&bytes)
        .map_err(|e| CliErr::fail(format!("cloak bench: invalid cloak-bench/1 JSON in {}: {e}", path.display())))
}

fn run_bench(dir: Option<PathBuf>, action: BenchAction) -> CliRes {
    let base = data_dir(dir);
    match action {
        BenchAction::Run {
            suite,
            endpoint,
            model,
            quant,
            runtime,
            adapter,
            draft_model,
            thinking,
            api_key_env,
            out,
            json,
        } => {
            let parsed_suite = BenchSuiteKind::parse(&suite).ok_or_else(|| {
                CliErr::invalid(format!(
                    "cloak bench run: unsupported --suite '{suite}' (expected speed-mem-v1 or tool-call-v1)"
                ))
            })?;
            let api_key = api_key_env
                .as_deref()
                .and_then(|var| std::env::var(var).ok())
                .filter(|v| !v.trim().is_empty());
            let cfg = BenchRunConfig {
                suite: parsed_suite,
                endpoint,
                model_id: model.unwrap_or_default(),
                quantization: quant,
                runtime_engine: runtime,
                adapter_name: adapter,
                draft_model,
                thinking_enabled: thinking,
                api_key,
                ..BenchRunConfig::default()
            };
            let saved = block_on_current_thread("cloak bench run", run_benchmark(&base, &cfg))?
                .ctx("cloak bench run")?;
            if let Some(ref out_path) = out {
                let bytes = serde_json::to_vec_pretty(&saved.envelope).ctx("cloak bench encode")?;
                storage::write_owner_only_atomically(out_path, &bytes)
                    .map_err(|e| CliErr::fail(format!("cloak bench run: failed writing {}: {e}", out_path.display())))?;
            }
            let payload = &saved.verification.payload;
            Ok(emit_json_or(json, &saved.envelope, |_| {
                println!("Cloak Local Benchmark complete (0 bytes out during run)");
                println!("  Suite:      {} ({})", payload.suite.id, payload.suite.used_for);
                println!("  Model:      {} ({})", payload.model.display_name, payload.runtime.setup_label);
                println!("  Machine:    {} · {} GB RAM ({})", payload.hardware.chip, payload.hardware.ram_gib, payload.hardware.os);
                println!("  Result:     {}  (peak RAM {:.2} GB, duration {} ms)", payload.metrics.headline_value, payload.metrics.peak_ram_gb, payload.metrics.duration_ms);
                if let Some(ttft) = payload.metrics.ttft_ms {
                    println!("  TTFT:       {} ms", ttft);
                }
                println!("  Trust tier: {} (SHA-256: {})", saved.verification.evidence_tier, saved.envelope.payload_sha256);
                println!("  Saved:      {}", saved.path.display());
                if let Some(ref out_path) = out {
                    println!("  Exported:   {}", out_path.display());
                }
            }))
        }
        BenchAction::List { json } => {
            let items = BenchStore::new(&base).list().ctx("cloak bench list")?;
            Ok(emit_json_or(json, &items, |list| {
                if list.is_empty() {
                    println!("No local benchmark receipts found in {}.", BenchStore::new(&base).receipts_dir().display());
                    return;
                }
                for item in list {
                    let p = &item.verification.payload;
                    let sub_badge = item.submission.as_ref().map(|s| format!("  [published: {}]", s.permalink)).unwrap_or_default();
                    println!(
                        "{}  {}  {}  {}  ({}){}  {}",
                        p.recorded_at,
                        p.suite.id,
                        p.model.display_name,
                        p.metrics.headline_value,
                        item.verification.evidence_tier,
                        sub_badge,
                        item.path.display()
                    );
                }
            }))
        }
        BenchAction::Inspect { file, json } => {
            let env = load_bench_envelope_file(&file)?;
            let verified = verify_envelope(&env).ctx("cloak bench inspect")?;
            Ok(emit_json_or(json, &json!({
                "envelope": env,
                "payload": verified.payload,
                "evidence_tier": verified.evidence_tier,
                "signer_key_id": verified.signer_key_id,
            }), |_| {
                let p = &verified.payload;
                println!("Schema:         {}", env.schema);
                println!("Payload SHA256: {}", verified.payload_sha256);
                println!("Evidence tier:  {}", verified.evidence_tier);
                if let Some(ref kid) = verified.signer_key_id {
                    println!("Signer key ID:  {}", kid);
                }
                println!("Machine:        {} ({} GB, {} {})", p.hardware.chip, p.hardware.ram_gib, p.hardware.os, p.hardware.os_version);
                println!("Model:          {} ({})", p.model.id, p.runtime.setup_label);
                println!("Suite:          {} v{} (digest {})", p.suite.id, p.suite.version, p.suite.digest_sha256);
                println!("Headline:       {}  (peak RAM {:.2} GB, duration {} ms)", p.metrics.headline_value, p.metrics.peak_ram_gb, p.metrics.duration_ms);
                println!("\nRedacted Payload JSON:");
                if let Ok(pretty) = serde_json::to_string_pretty(&verified.payload) {
                    println!("{pretty}");
                }
            }))
        }
        BenchAction::Verify { file, json } => {
            let env = load_bench_envelope_file(&file)?;
            match verify_envelope(&env) {
                Ok(v) => Ok(emit_json_or(json, &json!({
                    "valid": true,
                    "schema": env.schema,
                    "payload_sha256": v.payload_sha256,
                    "evidence_tier": v.evidence_tier,
                    "signer_key_id": v.signer_key_id,
                    "suite": v.payload.suite.id,
                    "headline_value": v.payload.metrics.headline_value,
                }), |_| {
                    println!("VALID  tier={}  sha256={}", v.evidence_tier, v.payload_sha256);
                    if let Some(ref kid) = v.signer_key_id {
                        println!("  signer_key_id: {kid}");
                    }
                    println!("  suite:         {}  headline: {}", v.payload.suite.id, v.payload.metrics.headline_value);
                })),
                Err(err) => {
                    if json {
                        println!("{}", serde_json::to_string_pretty(&json!({
                            "valid": false,
                            "error": err.to_string(),
                        })).unwrap_or_default());
                        Ok(ExitCode::FAILURE)
                    } else {
                        Err(CliErr::fail(format!("INVALID receipt: {err}")))
                    }
                }
            }
        }
        BenchAction::Submit {
            file,
            yes,
            handle,
            x_handle,
            source_url,
            api_url,
            config,
            profile,
            json,
        } => {
            let mut env = load_bench_envelope_file(&file)?;
            let mut verified = verify_envelope(&env).ctx("cloak bench submit")?;

            // Re-sign cleanly if explicit attribution flags were supplied.
            if handle.is_some() || x_handle.is_some() || source_url.is_some() {
                let mut updated = verified.payload.clone();
                updated.attribution = BenchAttribution::normalized(false, handle, x_handle, source_url);
                env = sign_payload(&base, &updated).ctx("cloak bench submit (re-sign attribution)")?;
                verified = verify_envelope(&env).ctx("cloak bench submit (verify re-signed)")?;
            }

            let profile_rank = |p: SecurityProfile| match p {
                SecurityProfile::LocalOnly => 0u8,
                SecurityProfile::AnonCloud => 1u8,
                SecurityProfile::PrivateCloud => 2u8,
            };
            let loaded_cfg = CloakConfig::load_or_default(&config.unwrap_or_else(CloakConfig::default_path));
            let base_profile = if loaded_cfg.offline_session_enforced {
                SecurityProfile::LocalOnly
            } else {
                loaded_cfg.security_profile()
            };
            let effective_profile = match profile {
                Some(ref raw) => {
                    let requested = parse_profile(raw).ok_or_else(|| {
                        CliErr::invalid(format!(
                            "cloak bench submit: invalid --profile '{raw}' (expected localOnly|anonCloud|privateCloud)"
                        ))
                    })?;
                    if profile_rank(requested) > profile_rank(base_profile) {
                        return Err(CliErr::fail(format!(
                            "cloak bench submit: --profile '{raw}' cannot widen active Cloak security posture ({base_profile:?}{}). Update Connections in Cloak Settings to allow submission.",
                            if loaded_cfg.offline_session_enforced { ", offline session enforced" } else { "" }
                        )));
                    }
                    requested
                }
                None => base_profile,
            };

            if !yes {
                let preview = json!({
                    "dry_run": true,
                    "security_profile": effective_profile,
                    "submission_allowed": check_submission_allowed(effective_profile).is_ok(),
                    "target_url": format!("{}/api/v1/cloak/benchmarks", api_url.trim_end_matches('/')),
                    "trust_boundaries": BENCH_TRUST_BOUNDARIES_URL,
                    "payload": verified.payload,
                    "envelope": env,
                });
                return Ok(emit_json_or(json, &preview, |_| {
                    println!("=== Cloak Benchmark Submission Preview (DRY RUN — 0 bytes sent) ===");
                    println!("Target:  {}/api/v1/cloak/benchmarks", api_url.trim_end_matches('/'));
                    println!("Profile: {:?}{}", effective_profile, if effective_profile != SecurityProfile::PrivateCloud { "  [BLOCKED: direct HTTPS submission requires privateCloud]" } else { "" });
                    println!("Tier:    {}  (see {})", verified.evidence_tier, BENCH_TRUST_BOUNDARIES_URL);
                    println!("\nExact Redacted Payload JSON:");
                    if let Ok(pretty) = serde_json::to_string_pretty(&verified.payload) {
                        println!("{pretty}");
                    }
                    println!("\nRe-run with --yes to submit this exact signed receipt.");
                }));
            }

            check_submission_allowed(effective_profile).ctx("cloak bench submit")?;
            let receipt = block_on_current_thread(
                "cloak bench submit",
                submit_envelope(&env, effective_profile, &api_url),
            )?
            .ctx("cloak bench submit")?;
            let _ = BenchStore::new(&base).record_submission(&env.payload_sha256, receipt.clone());

            Ok(emit_json_or(json, &receipt, |r| {
                println!("Submitted signed benchmark receipt!");
                println!("  ID:          {}", r.id);
                println!("  Permalink:   {}", r.permalink);
                if let Some(ref card) = r.card_png_url {
                    println!("  Card PNG:    {card}");
                }
                if let Some(ref poster) = r.poster_png_url {
                    println!("  Poster PNG:  {poster}");
                }
                println!("  Trust tier:  {}", r.evidence_tier);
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
            &["cloak", "siwa", "propose-grant", "00000000-0000-0000-0000-000000000001", "--actions", "regents_check_in", "--max-calls", "5", "--json"],
            &["cloak", "siwa", "proposals", "--json"],
            &["cloak", "siwa", "exec", "00000000-0000-0000-0000-000000000001", "--grant", "00000000-0000-0000-0000-000000000002", "--action", "regents_check_in", "--json"],
            &["cloak", "siwa", "audit", "--limit", "10", "--json"],
            &["cloak", "bench", "run", "--suite", "speed-mem-v1", "--endpoint", "http://127.0.0.1:8742", "--model", "qwen4", "--quant", "4-bit", "--runtime", "MLX", "--adapter", "pi-lora-v1", "--out", "receipt.json"],
            &["cloak", "bench", "list", "--json"],
            &["cloak", "bench", "inspect", "receipt.json", "--json"],
            &["cloak", "bench", "verify", "receipt.json", "--json"],
            &["cloak", "bench", "submit", "receipt.json", "--yes", "--handle", "alice", "--x-handle", "alice_ai", "--api-url", "https://regents.sh"],
            &["cloak", "home", "status", "--json"],
            &["cloak", "home", "packs"],
            &["cloak", "home", "proposals", "--all-domains"],
            &["cloak", "home", "draft", "00000000-0000-0000-0000-000000000001"],
            &["cloak", "home", "approve", "00000000-0000-0000-0000-000000000001", "--proposal-hash", "sha256:abc", "--epoch", "1"],
            &["cloak", "home", "deny", "00000000-0000-0000-0000-000000000001", "--reason", "not needed"],
            &["cloak", "home", "jobs"],
            &["cloak", "home", "receipts", "--limit", "10"],
        ];
        for argv in cases { Cli::try_parse_from(*argv).unwrap_or_else(|e| panic!("failed {argv:?}: {e}")); }
    }

    #[test]
    fn renders_hardened_systemd_user_unit_and_registers_wired_app_key() {
        let unit = render_systemd_unit(Path::new("/usr/local/bin/cloak"), 8742, Some("http://127.0.0.1:11434"));
        for needle in ["[Unit]", "ExecStart=\"/usr/local/bin/cloak\" serve --port 8742 --local-url \"http://127.0.0.1:11434\"", "NoNewPrivileges=yes", "RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK", "UMask=0077", "WantedBy=default.target"] {
            assert!(unit.contains(needle), "missing {needle}");
        }
        assert!(!unit.contains("PrivateTmp=yes"), "unprivileged user unit must avoid PrivateTmp mount namespace failures");
        assert_eq!(quote_systemd_arg("/opt/100%/cloak\n--evil"), "\"/opt/100%%/cloak --evil\"");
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

    #[test]
    fn bench_cli_verify_inspect_list_and_submit_security_profile_gate() {
        let dir = tempfile::tempdir().unwrap();
        let payload = cloak_core::BenchPayload {
            recorded_at: "2026-12-13T19:30:00Z".into(),
            machine_slug: "apple-m5-pro-64gb".into(),
            hardware: cloak_core::BenchHardware {
                chip: "Apple M5 Pro".into(),
                chip_family: "M5 Pro".into(),
                ram_gib: 64,
                gpu_vram_gib: Some(48),
                os: "macOS".into(),
                os_version: "26.2".into(),
                arch: "arm64".into(),
                form_factor: Some("Mac mini".into()),
            },
            model: cloak_core::BenchModel::infer("mlx-community/Qwen4-35B-A3B-4bit", Some("4-bit"), None, None, None),
            runtime: cloak_core::BenchRuntime {
                engine: "MLX".into(),
                engine_version: None,
                cloak_version: "0.11.0-beta.1".into(),
                cloak_channel: "cli-macos".into(),
                setup_label: "MLX 4-bit".into(),
            },
            suite: BenchSuiteKind::SpeedMem.metadata(),
            metrics: cloak_core::BenchMetrics {
                headline_value: "121.2 tok/s".into(),
                headline_numeric: 121.2,
                headline_unit: "tok/s".into(),
                decode_tok_s: Some(121.2),
                prefill_tok_s: Some(890.4),
                ttft_ms: Some(210),
                peak_ram_gb: 22.4,
                context_tokens: 512,
                duration_ms: 14_820,
                cases_ok: None,
                cases_total: None,
                tokens_used: 1024,
                thermal_state: "nominal".into(),
                thinking_enabled: false,
            },
            attribution: BenchAttribution::default(),
        };
        let env = sign_payload(dir.path(), &payload).unwrap();
        let saved = BenchStore::new(dir.path()).save(&env).unwrap();

        // Verify & inspect & list succeed cleanly
        assert_eq!(run_bench(Some(dir.path().to_path_buf()), BenchAction::Verify { file: saved.path.clone(), json: true }).unwrap(), ExitCode::SUCCESS);
        assert_eq!(run_bench(Some(dir.path().to_path_buf()), BenchAction::Inspect { file: saved.path.clone(), json: true }).unwrap(), ExitCode::SUCCESS);
        assert_eq!(run_bench(Some(dir.path().to_path_buf()), BenchAction::List { json: true }).unwrap(), ExitCode::SUCCESS);

        // Write an explicit PrivateCloud config so narrowing via --profile can be tested cleanly.
        let priv_cfg_path = dir.path().join("cfg-private.json");
        let mut priv_cfg = CloakConfig::default();
        priv_cfg.set_security_profile(SecurityProfile::PrivateCloud);
        priv_cfg.save(&priv_cfg_path).unwrap();

        // Submit without --yes is a dry-run preview (exits 0 without network)
        assert_eq!(
            run_bench(
                Some(dir.path().to_path_buf()),
                BenchAction::Submit {
                    file: saved.path.clone(),
                    yes: false,
                    handle: None,
                    x_handle: None,
                    source_url: None,
                    api_url: DEFAULT_BENCH_API_URL.into(),
                    config: Some(priv_cfg_path.clone()),
                    profile: Some("localOnly".into()),
                    json: true,
                }
            ).unwrap(),
            ExitCode::SUCCESS
        );

        // Submit with --yes under localOnly or anonCloud fails closed before network!
        for blocked_profile in ["localOnly", "anonCloud"] {
            let blocked = run_bench(
                Some(dir.path().to_path_buf()),
                BenchAction::Submit {
                    file: saved.path.clone(),
                    yes: true,
                    handle: None,
                    x_handle: None,
                    source_url: None,
                    api_url: DEFAULT_BENCH_API_URL.into(),
                    config: Some(priv_cfg_path.clone()),
                    profile: Some(blocked_profile.into()),
                    json: false,
                },
            );
            assert!(blocked.is_err(), "expected {blocked_profile} to fail closed");
        }

        // --profile privateCloud MUST NOT widen LocalOnly or AnonCloud config posture.
        for (name, cfg_profile) in [("cfg-local.json", SecurityProfile::LocalOnly), ("cfg-anon.json", SecurityProfile::AnonCloud)] {
            let cfg_path = dir.path().join(name);
            let mut cfg = CloakConfig::default();
            cfg.set_security_profile(cfg_profile);
            cfg.save(&cfg_path).unwrap();
            let err = run_bench(
                Some(dir.path().to_path_buf()),
                BenchAction::Submit {
                    file: saved.path.clone(),
                    yes: true,
                    handle: None,
                    x_handle: None,
                    source_url: None,
                    api_url: DEFAULT_BENCH_API_URL.into(),
                    config: Some(cfg_path),
                    profile: Some("privateCloud".into()),
                    json: false,
                },
            )
            .unwrap_err();
            assert!(err.1.contains("cannot widen"), "expected cannot-widen refusal for {cfg_profile:?}, got: {}", err.1);
        }
    }

    #[test]
    fn home_cli_status_packs_proposals_draft_approve_deny_and_receipts() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().to_path_buf();
        let now = chrono::Utc::now();
        let live = cloak_core::PolicyEpochStore::open(&data)
            .observe(cloak_core::PolicyDimensions { security_profile: SecurityProfile::LocalOnly, offline_session_enforced: true, ..Default::default() }, now)
            .unwrap();
        let mut packs = cloak_core::ProjectContextPackStore::open(&data).unwrap();
        let pid = uuid::Uuid::new_v4();
        packs
            .upsert_pack(
                cloak_core::ProjectContextPack {
                    project_id: pid,
                    name: "CLI Pack".into(),
                    pack_version: 1,
                    pack_sha256: String::new(),
                    approved_folders: vec![],
                    output_folder: None,
                    private_terms: vec![],
                    local_notes: "CLI test".into(),
                    allowed_providers: vec![],
                    max_task_cost_micro_usd: None,
                    handoff_artifacts: vec![],
                    updated_at: now,
                },
                now,
            )
            .unwrap();
        let agent = cloak_core::Principal {
            principal_id: uuid::Uuid::new_v4(),
            kind: cloak_core::PrincipalKind::LocalApp,
            label: "Claude Code".into(),
            parent_principal_id: None,
            harness_id: Some("claude-code".into()),
        };
        let p1 = packs.rehearse_handoff(&agent, &live, pid, "CLI Handoff", "# CLI\nVerified draft.", now).unwrap();
        let p2 = packs.rehearse_handoff(&agent, &live, pid, "CLI Deny", "# Deny\nDrop me.", now).unwrap();

        assert_eq!(run_home(Some(data.clone()), HomeAction::Status, true).unwrap(), ExitCode::SUCCESS);
        assert_eq!(run_home(Some(data.clone()), HomeAction::Packs, true).unwrap(), ExitCode::SUCCESS);
        assert_eq!(run_home(Some(data.clone()), HomeAction::Proposals { all_domains: true }, true).unwrap(), ExitCode::SUCCESS);
        assert_eq!(run_home(Some(data.clone()), HomeAction::Draft { proposal_id: p1.proposal_id.to_string() }, true).unwrap(), ExitCode::SUCCESS);
        // Wrong epoch MUST fail closed!
        assert!(run_home(Some(data.clone()), HomeAction::Approve { proposal_id: p1.proposal_id.to_string(), proposal_hash: p1.proposal_hash.clone(), epoch: 99 }, true).is_err());
        // Exact epoch + hash approves cleanly!
        assert_eq!(
            run_home(Some(data.clone()), HomeAction::Approve { proposal_id: p1.proposal_id.to_string(), proposal_hash: p1.proposal_hash, epoch: live.policy_epoch }, true).unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(run_home(Some(data.clone()), HomeAction::Deny { proposal_id: p2.proposal_id.to_string(), reason: Some("no".into()) }, true).unwrap(), ExitCode::SUCCESS);
        assert_eq!(run_home(Some(data.clone()), HomeAction::Jobs, true).unwrap(), ExitCode::SUCCESS);
        assert_eq!(run_home(Some(data), HomeAction::Receipts { limit: 10 }, true).unwrap(), ExitCode::SUCCESS);
    }

    #[test]
    fn mcp_bridge_target_policy_enforces_loopback_profile_and_offline_session() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.json");

        // Loopback targets are always allowed even without --allow-remote-url and under LocalOnly + offline.
        let mut local_offline = CloakConfig::default();
        local_offline.set_security_profile(SecurityProfile::LocalOnly);
        local_offline.offline_session_enforced = true;
        local_offline.save(&cfg_path).unwrap();
        for url in [
            "http://127.0.0.1:8742/v1/context/mcp",
            "http://localhost:8742/v1/context/mcp",
            "http://[::1]:8742/v1/context/mcp",
        ] {
            assert!(
                check_mcp_bridge_target_policy(url, false, Some(&cfg_path)).unwrap(),
                "loopback URL should be allowed: {url}"
            );
        }

        // Non-loopback without --allow-remote-url is refused.
        let remote = "https://remote.example.ts.net/v1/context/mcp";
        let err_flag =
            check_mcp_bridge_target_policy(remote, false, Some(&cfg_path)).unwrap_err();
        assert!(
            err_flag.contains("--allow-remote-url"),
            "unexpected error: {err_flag}"
        );

        // Non-loopback with --allow-remote-url under LocalOnly is refused.
        let mut local_only = CloakConfig::default();
        local_only.set_security_profile(SecurityProfile::LocalOnly);
        local_only.save(&cfg_path).unwrap();
        let err_local =
            check_mcp_bridge_target_policy(remote, true, Some(&cfg_path)).unwrap_err();
        assert!(
            err_local.contains("PrivateCloud"),
            "unexpected error: {err_local}"
        );

        // Non-loopback under AnonCloud is refused.
        let mut anon = CloakConfig::default();
        anon.set_security_profile(SecurityProfile::AnonCloud);
        anon.save(&cfg_path).unwrap();
        let err_anon =
            check_mcp_bridge_target_policy(remote, true, Some(&cfg_path)).unwrap_err();
        assert!(
            err_anon.contains("PrivateCloud"),
            "unexpected error: {err_anon}"
        );

        // Non-loopback under PrivateCloud + Offline Session is refused.
        let mut priv_offline = CloakConfig::default();
        priv_offline.set_security_profile(SecurityProfile::PrivateCloud);
        priv_offline.offline_session_enforced = true;
        priv_offline.save(&cfg_path).unwrap();
        let err_off =
            check_mcp_bridge_target_policy(remote, true, Some(&cfg_path)).unwrap_err();
        assert!(
            err_off.contains("Offline Session"),
            "unexpected error: {err_off}"
        );

        // Non-loopback under PrivateCloud + online succeeds with is_loopback = false.
        let mut priv_online = CloakConfig::default();
        priv_online.set_security_profile(SecurityProfile::PrivateCloud);
        priv_online.offline_session_enforced = false;
        priv_online.save(&cfg_path).unwrap();
        assert!(
            !check_mcp_bridge_target_policy(remote, true, Some(&cfg_path)).unwrap()
        );

        // Plaintext http:// non-loopback URL MUST be refused even with --allow-remote-url under PrivateCloud.
        let err_http = check_mcp_bridge_target_policy(
            "http://remote.example.ts.net/v1/context/mcp",
            true,
            Some(&cfg_path),
        )
        .unwrap_err();
        assert!(
            err_http.contains("https://"),
            "expected https:// refusal, got: {err_http}"
        );

        // Non-existent explicit --config path MUST be rejected before falling back to defaults.
        let missing_cfg = dir.path().join("does-not-exist.json");
        let err_missing =
            check_mcp_bridge_target_policy(remote, true, Some(&missing_cfg)).unwrap_err();
        assert!(
            err_missing.contains("does not exist"),
            "expected missing config refusal, got: {err_missing}"
        );
    }
}
