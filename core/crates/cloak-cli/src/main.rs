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
    ContextPermissionScope, CoverTrafficPolicy, CrossRailBridgePolicy, DEFAULT_DOOR_PORT,
    DetectedCodingTool, DoorRoute, EncryptedCredentialStore, FirewallLevel,
    FormalVerificationCatalog, GpuBackend, InstalledModelStatus, LocalFolderRagIndex,
    LocalToolDetector, MCPAuditLogger, MCPFirewallDecision, MCPFirewallEngine, MCPFirewallPolicy,
    PermissionCenter, PermissionDuration, PlatformKind, PrivacyShieldPolicy, PrivateInboxSource,
    PrivateInboxStore, ReceiptBundleCheck, RegentsAccountManager, ScrubEngine, ScrubSecretHit,
    SecretStore, SecurityProfile, SpendLedger, SpendPolicy, check_hyperv_preflight,
    constant_time_eq, control, default_models_dir, detect_gpu_backend, formal_verification_catalog,
    generate_app_api_key, is_valid_evm_address, locate_tor_binary, parse_usd_to_micro,
    regents_account_trust_line, run_secret_firewall_demo, scan_installed_models, sha256_file_hex,
    storage, verify_receipt_bundle_file, worker_sandbox_posture_summary,
};
use cloak_door::{
    CloudRouteSettings, CompositeUpstreamAdapter, DoorServer, DoorState, LoopbackUpstreamAdapter,
    SenderSidecarClient, UpstreamAdapter, locate_llama_server, locate_sender_sidecar,
};
use serde::Serialize;

/// Regents Cloak cross-platform CLI.
/// Structurally never logs or echoes raw secrets on check/audit paths.
#[derive(Debug, Parser)]
#[command(
    name = "cloak",
    version,
    about = "Regents Cloak — local-first AI privacy gateway, MCP firewall, and secret scrubber."
)]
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
    /// Run the localhost-only (127.0.0.1) CloakDoor OpenAI + Anthropic gateway.
    Serve(ServeArgs),
    /// Scrub secrets/PII from stdin or check files and staged Git diffs for leaked credentials.
    Scrub(ScrubArgs),
    /// Wrap a stdio MCP server behind Cloak's local Privacy Shield and tool policy firewall.
    McpProxy(McpProxyArgs),
    /// Detect, wire, or unwire local coding agents (Claude Code, Codex, OpenCode, Goose, etc.).
    Agents(AgentsArgs),
    /// Index and search local folders with SQLite FTS5 + Obsidian metadata (100% on-device).
    Rag(RagArgs),
    /// Export or inspect portable password-encrypted `.cloakvault` wallet backups.
    Vault(VaultArgs),
    /// Inspect curated local GGUF models, disk installation status, and detected GPU backend.
    Models(ModelsArgs),
    /// Validate or fetch Relay.link cross-rail bridge quotes across Arc, Base, Tempo, and Ethereum.
    Bridge(BridgeArgs),
    /// Inspect managed Tor Expert Bundle discovery and cover traffic policy.
    Tor(TorArgs),
    /// Run Windows HCS / Hyper-V sealed NIC-less Linux MicroVM preflight diagnostics.
    Hyperv(HypervArgs),
    /// Inspect local build posture & formal verification catalog, or verify an exported CloudReceiptBundle.
    Trust(TrustArgs),
    /// Report live privacy, firewall, Tor, worker-sandbox, and formal verification posture.
    Posture(PostureArgs),
    /// Verify a downloaded Windows/Linux Cloak installer's SHA-256 against a release feed or digest.
    VerifyRelease(VerifyReleaseArgs),
    /// Manage the Linux `systemd --user` background service (`cloakd.service`) for CloakDoor.
    Service(ServiceArgs),
    /// Toggle the Regents Cloak Quick Bar in a running desktop session (ideal for Wayland WM shortcuts).
    Quickbar(QuickbarArgs),
    /// Toggle the Regents Cloak 2-ring Radial Command Wheel in a running desktop session (ideal for Wayland WM shortcuts).
    Wheel(QuickbarArgs),
    /// Manage your local Portable AI Profile (5 categories, Review Queue, JSON/Markdown import & export).
    Profile(ProfileArgs),
    /// Capture, list, and triage owner-only Private Inbox notes and files.
    Inbox(InboxArgs),
    /// Inspect, grant, revoke, and audit execution-boundary Personal Permission Center rules.
    Permissions(PermissionsArgs),
    /// Run zero-network local verification demos (such as Secret Firewall Demo 03).
    Demo(DemoArgs),
}

#[derive(Debug, Args)]
struct ControlArgs {
    /// Print versioned JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct ServeArgs {
    /// Localhost TCP port to bind on 127.0.0.1 (default: 8742).
    #[arg(long, default_value_t = DEFAULT_DOOR_PORT)]
    port: u16,
    /// Optional loopback local AI server URL (e.g. http://127.0.0.1:11434). Non-loopback URLs are rejected.
    #[arg(long)]
    local_url: Option<String>,
    /// Override default route (local, near, venice, tempo, zkapi).
    #[arg(long)]
    route: Option<String>,
    /// Override SecurityProfile (localOnly, anonCloud, privateCloud).
    #[arg(long)]
    profile: Option<String>,
    /// Print the generated one-time bearer key to stderr for local development wiring.
    #[arg(long)]
    print_key: bool,
}

#[derive(Debug, Args)]
struct ScrubArgs {
    /// Check mode: report file, line, and secret class without printing raw secrets. Exits 2 on any hit.
    #[arg(long)]
    check: bool,
    /// Scan staged Git diff additions (`git diff --cached -U0`). Exits 2 if any secret is staged.
    #[arg(long)]
    staged: bool,
    /// Install a reversible `cloak scrub --staged` pre-commit hook in the current Git repository.
    #[arg(long)]
    install_hook: bool,
    /// Also mask private entities (emails, ETH addresses, ENS names, home paths, IPs, private terms).
    #[arg(long)]
    mask_entities: bool,
    /// Custom private terms to mask when `--mask-entities` is set.
    #[arg(long = "private-term")]
    private_terms: Vec<String>,
    /// Print machine-readable JSON.
    #[arg(long)]
    json: bool,
    /// Optional file paths to inspect (reads stdin when omitted).
    files: Vec<String>,
}

#[derive(Debug, Args)]
struct McpProxyArgs {
    /// Block mutating/destructive MCP tool calls unless allowlisted.
    #[arg(long)]
    read_only: bool,
    /// Disable blocking outbound MCP requests containing detected secrets.
    #[arg(long)]
    no_block_secrets: bool,
    /// Disable scrubbing detected secrets from MCP server responses.
    #[arg(long)]
    no_scrub_responses: bool,
    /// Mask private entities in outbound `tools/call` arguments.
    #[arg(long)]
    mask_entities: bool,
    /// Comma-separated or repeated strict tool allowlist.
    #[arg(long = "allow-tools")]
    allow_tools: Vec<String>,
    /// Comma-separated or repeated tool denylist (always wins).
    #[arg(long = "deny-tools")]
    deny_tools: Vec<String>,
    /// Custom private terms to mask when `--mask-entities` is set.
    #[arg(long = "private-term")]
    private_terms: Vec<String>,
    /// Custom path for redacted owner-only JSONL audit log.
    #[arg(long)]
    audit_log: Option<PathBuf>,
    /// Disable writing redacted MCP audit logs.
    #[arg(long)]
    no_audit_log: bool,
    /// Print a drop-in MCP JSON config snippet instead of executing the wrapped server.
    #[arg(long)]
    print_config: bool,
    /// Server name key used with `--print-config` (defaults to wrapped executable basename).
    #[arg(long)]
    server_name: Option<String>,
    /// Wrapped stdio MCP server command and arguments (pass after `--`).
    #[arg(last = true)]
    command: Vec<String>,
}

#[derive(Debug, Args)]
struct AgentsArgs {
    #[command(subcommand)]
    action: AgentsAction,
}

#[derive(Debug, Subcommand)]
enum AgentsAction {
    /// Detect installed coding agents and check whether each is wired to Cloak.
    Detect {
        #[arg(long, default_value_t = DEFAULT_DOOR_PORT)]
        port: u16,
        #[arg(long)]
        json: bool,
    },
    /// Safely wire a coding agent to Cloak's localhost gateway with a reversible backup.
    Wire {
        /// Tool ID (e.g. claude-code, codex, opencode, goose, prime-agent, fx, aider, cline, continue, zed, hermes, grok-build).
        tool_id: String,
        #[arg(long, default_value_t = DEFAULT_DOOR_PORT)]
        port: u16,
        /// Optional Cloak bearer API key (generates a fresh key if omitted).
        #[arg(long)]
        api_key: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Reverse Cloak's wiring for a coding agent and restore backed-up settings.
    Unwire {
        tool_id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
struct RagArgs {
    #[command(subcommand)]
    action: RagAction,
}

#[derive(Debug, Subcommand)]
enum RagAction {
    /// Add and index a local folder into Cloak's on-device SQLite FTS5 index.
    Index {
        /// Folder path to index.
        path: PathBuf,
        /// Optional custom SQLite database path.
        #[arg(long)]
        db: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Search indexed local folders using BM25 + Obsidian metadata.
    Search {
        /// Search query string.
        query: String,
        /// Maximum number of line-cited hits to return.
        #[arg(long, default_value_t = 6)]
        limit: usize,
        /// Optional custom SQLite database path.
        #[arg(long)]
        db: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
struct VaultArgs {
    #[command(subcommand)]
    action: VaultAction,
}

#[derive(Debug, Subcommand)]
enum VaultAction {
    /// Export encrypted wallets from Cloak's credential store into a portable `.cloakvault` file.
    Export {
        /// Destination `.cloakvault` file path.
        dest: PathBuf,
        /// Name of environment variable holding the recovery passphrase (reads from stdin if omitted).
        #[arg(long)]
        passphrase_env: Option<String>,
        /// Optional custom encrypted credential store path (`credentials.enc`).
        #[arg(long)]
        credentials: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Verify and inspect a `.cloakvault` backup file read-only without importing keys.
    Inspect {
        /// Path to the `.cloakvault` file to verify and inspect.
        file: PathBuf,
        /// Name of environment variable holding the recovery passphrase (reads from stdin if omitted).
        #[arg(long)]
        passphrase_env: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
struct ModelsArgs {
    #[command(subcommand)]
    action: ModelsAction,
}

#[derive(Debug, Subcommand)]
enum ModelsAction {
    /// List curated local models from `reference/models.json` and check on-disk install status.
    List {
        /// Optional custom local models directory (defaults to `<data_dir>/models`).
        #[arg(long)]
        models_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
struct BridgeArgs {
    #[command(subcommand)]
    action: BridgeAction,
}

#[derive(Debug, Subcommand)]
enum BridgeAction {
    /// Validate a cross-chain bridge route and optionally query a live Relay.link quote via `cloak-sender`.
    Quote {
        /// Origin asset (`arcUSDC`, `baseUSDC`, `tempoUSDCe`, `ethereumETH`).
        #[arg(long)]
        origin: String,
        /// Destination asset (`arcUSDC`, `baseUSDC`, `tempoUSDCe`, `ethereumETH`).
        #[arg(long)]
        destination: String,
        /// Human-readable transfer amount (e.g. `5`, `$10.50`, `0.01`).
        #[arg(long)]
        amount: String,
        /// Origin 0x EVM address (required when fetching a live quote).
        #[arg(long)]
        user: Option<String>,
        /// Destination 0x EVM address (defaults to `--user`).
        #[arg(long)]
        recipient: Option<String>,
        /// Optional loopback TCP address of a running `cloak-sender` (`127.0.0.1:<port>`).
        #[arg(long)]
        sender_tcp: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
struct TorArgs {
    #[command(subcommand)]
    action: TorAction,
}

#[derive(Debug, Subcommand)]
enum TorAction {
    /// Inspect Tor Expert Bundle binary discovery and zkAPI cover traffic lock.
    Status {
        /// Optional custom Cloak data directory.
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
struct HypervArgs {
    #[command(subcommand)]
    action: HypervAction,
}

#[derive(Debug, Subcommand)]
enum HypervAction {
    /// Run Windows HCS / Hyper-V (`AF_HYPERV`) sealed NIC-less MicroVM preflight checks.
    Check {
        /// Optional custom Cloak data directory holding `guest/Image`, `guest/initrd.gz`, and `guest/payment-disk.vhdx`.
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
struct TrustArgs {
    #[command(subcommand)]
    action: TrustAction,
}

#[derive(Debug, Subcommand)]
enum TrustAction {
    /// Report executable SHA-256 fingerprint, Security Profile, firewall posture, Tor status, and formal verification catalog.
    Status {
        /// Optional custom Cloak config file path (defaults to `<data_dir>/config.json`).
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Verify the canonical SHA-256 integrity digest of an exported Mac or Windows CloudReceiptBundle JSON file.
    Verify {
        /// Path to the exported `CloudReceiptBundle` JSON file (max 25 MiB).
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
struct PostureArgs {
    /// Optional custom Cloak config file path (defaults to `<data_dir>/config.json`).
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct VerifyReleaseArgs {
    /// Path to the downloaded installer binary (`.exe`, `.msi`, `.deb`, `.rpm`, `.AppImage`).
    #[arg(long)]
    installer: PathBuf,
    /// Path to a Cloak release feed JSON (e.g. `windows/beta-update.json`).
    #[arg(long)]
    feed: Option<PathBuf>,
    /// Platform key inside `--feed` (e.g. `windows-x86_64-nsis`, `windows-x86_64-msi`).
    /// Auto-detected from installer filename when omitted.
    #[arg(long)]
    platform: Option<String>,
    /// Direct expected SHA-256 hex digest (64 hex characters) for offline verification without a feed file.
    #[arg(long)]
    expected_sha256: Option<String>,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct ServiceArgs {
    #[command(subcommand)]
    action: ServiceAction,
}

#[derive(Debug, Subcommand)]
enum ServiceAction {
    /// Generate `~/.config/systemd/user/cloakd.service` and optionally enable it with `systemctl --user`.
    Install {
        /// Localhost TCP port for CloakDoor (`127.0.0.1:<port>`).
        #[arg(long, default_value_t = DEFAULT_DOOR_PORT)]
        port: u16,
        /// Optional loopback local AI server URL passed to `cloak serve --local-url`.
        #[arg(long)]
        local_url: Option<String>,
        /// Write the unit file without invoking `systemctl --user enable --now`.
        #[arg(long)]
        no_enable: bool,
        #[arg(long)]
        json: bool,
    },
    /// Show whether `cloakd.service` is installed and active.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Stop/disable (unless `--no-disable`) and remove `~/.config/systemd/user/cloakd.service`.
    Uninstall {
        /// Remove the unit file without invoking `systemctl --user disable --now`.
        #[arg(long)]
        no_disable: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
struct QuickbarArgs {
    /// Optional explicit path to the Regents Cloak desktop binary for single-instance IPC fallback.
    #[arg(long)]
    app_bin: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct ProfileArgs {
    /// Optional custom Cloak data directory.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    action: ProfileAction,
}

#[derive(Debug, Subcommand)]
enum ProfileAction {
    /// List Portable AI Profile entries and enabled categories.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Add an approved manual item to one of the 5 profile categories.
    Add {
        /// Category: about_me, how_i_work, my_projects, what_ive_learned, my_instructions.
        #[arg(long)]
        category: String,
        /// Item text.
        text: String,
        #[arg(long)]
        json: bool,
    },
    /// Approve a pending Review Queue candidate by UUID.
    Approve {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Delete a profile entry by UUID.
    Delete {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Import ChatGPT/Claude JSON or Markdown/text notes into the Review Queue (scrubs secrets).
    Import {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Export approved Portable AI Profile items as Markdown or JSON.
    Export {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
struct InboxArgs {
    /// Optional custom Cloak data directory.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    action: InboxAction,
}

#[derive(Debug, Subcommand)]
enum InboxAction {
    /// List owner-only Private Inbox items.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Capture a local note into Private Inbox.
    Capture {
        #[arg(long)]
        title: Option<String>,
        body: String,
        #[arg(long)]
        json: bool,
    },
    /// Import a local text file into Private Inbox (refuses .env and key files).
    ImportFile {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Stage an inbox item into the Portable AI Profile Review Queue.
    TriageProfile {
        id: String,
        #[arg(long, default_value = "what_ive_learned")]
        category: String,
        #[arg(long)]
        json: bool,
    },
    /// Delete a Private Inbox item by UUID.
    Delete {
        id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
struct PermissionsArgs {
    /// Optional custom Cloak data directory.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    action: PermissionsAction,
}

#[derive(Debug, Subcommand)]
enum PermissionsAction {
    /// List active execution-boundary agent permission grants.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Issue a scoped permission grant for a Connected App UUID.
    Grant {
        #[arg(long)]
        app_id: String,
        #[arg(long)]
        app_name: String,
        /// Scope: read_library_files, read_ai_profile, read_memory, read_projects, write_drafts.
        #[arg(long)]
        scope: String,
        /// Duration: once, one_hour, until_revoked.
        #[arg(long, default_value = "one_hour")]
        duration: String,
        /// Optional approved output folder for write_drafts.
        #[arg(long)]
        output_folder: Option<String>,
        /// Optional temporary inference spend budget in USD (e.g. "0.50").
        #[arg(long)]
        budget_usd: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Revoke an active permission grant by UUID.
    Revoke {
        grant_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Print the redacted Personal Permission Center access audit log.
    Audit {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
struct DemoArgs {
    #[command(subcommand)]
    action: DemoAction,
}

#[derive(Debug, Subcommand)]
enum DemoAction {
    /// Run the zero-network Privacy Shield secret-blocking and PII alias-masking self-test (Demo 03).
    Firewall {
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::Status(args) => run_control(control::Command::Status, args),
        Commands::Start(args) => run_control(control::Command::Start, args),
        Commands::Pause(args) => run_control(control::Command::Pause, args),
        Commands::Resume(args) => run_control(control::Command::Resume, args),
        Commands::Stop(args) => run_control(control::Command::Stop, args),
        Commands::Verify(args) => run_control(control::Command::Verify, args),
        Commands::Doctor(args) => run_control(control::Command::Doctor, args),
        Commands::Serve(args) => run_serve(args),
        Commands::Scrub(args) => run_scrub(args),
        Commands::McpProxy(args) => run_mcp_proxy(args),
        Commands::Agents(args) => run_agents(args),
        Commands::Rag(args) => run_rag(args),
        Commands::Vault(args) => run_vault(args),
        Commands::Models(args) => run_models(args),
        Commands::Bridge(args) => run_bridge(args),
        Commands::Tor(args) => run_tor(args),
        Commands::Hyperv(args) => run_hyperv(args),
        Commands::Trust(args) => run_trust(args),
        Commands::Posture(args) => run_trust_status(args.config, args.json),
        Commands::VerifyRelease(args) => run_verify_release(args),
        Commands::Service(args) => run_service(args),
        Commands::Quickbar(args) => run_desktop_overlay(args, "toggle-quickbar", "--quickbar", "Quick Bar", "cloak quickbar"),
        Commands::Wheel(args) => run_desktop_overlay(args, "toggle-wheel", "--wheel", "Command Wheel", "cloak wheel"),
        Commands::Profile(args) => run_profile(args),
        Commands::Inbox(args) => run_inbox(args),
        Commands::Permissions(args) => run_permissions(args),
        Commands::Demo(args) => run_demo(args),
    }
}

/// Sends `command` to the running app and prints its answer; `start` opens
/// Cloak first when it isn't open. Exits 1 when the command was refused, the
/// app cannot be reached, or Cloak needs attention.
fn run_control(command: control::Command, args: ControlArgs) -> ExitCode {
    let answer = match control::send(command) {
        Err(control::ControlError::NotRunning) if command == control::Command::Start => {
            open_and_send(command)
        }
        answer => answer,
    };
    let (text, failed) = control_output(answer, args.json);
    println!("{text}");
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// How long `cloak start` waits for the Cloak it opens to answer, as on the Mac.
const OPEN_LIMIT: Duration = Duration::from_secs(30);

/// Opens the Cloak this `cloak` was installed with, in the tray, and sends
/// `command` once it answers. Windows gives no notice when the app makes its
/// channel, so the channel is tried every 200 milliseconds until then.
fn open_and_send(command: control::Command) -> Result<control::Response, control::ControlError> {
    // On Windows `cloak.exe` sits in `cli/`, beside `regents-cloak.exe`; on Linux/Unix
    // `cloak` and `regents-cloak` sit together in `/usr/bin` (or `$APPDIR/usr/bin`).
    let app = {
        #[cfg(windows)]
        {
            std::env::current_exe()
                .ok()
                .and_then(|exe| Some(exe.parent()?.parent()?.join("regents-cloak.exe")))
                .filter(|app| app.is_file())
                .or_else(|| locate_desktop_binary(None))
        }
        #[cfg(not(windows))]
        {
            locate_desktop_binary(None)
        }
    }
    .ok_or(control::ControlError::NotRunning)?;
    control::open_app(&app).map_err(|error| {
        control::ControlError::Failed(format!("cannot open {}: {error}", app.display()))
    })?;
    let deadline = Instant::now() + OPEN_LIMIT;
    loop {
        match control::send(command) {
            Err(control::ControlError::NotRunning) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(200));
            }
            Err(control::ControlError::NotRunning) => {
                let limit = OPEN_LIMIT.as_secs();
                return Err(control::ControlError::Failed(format!(
                    "Cloak did not open within {limit} seconds"
                )));
            }
            answer => return answer,
        }
    }
}

/// What `cloak` prints for an answer from the app, and whether it exits 1.
fn control_output(
    answer: Result<control::Response, control::ControlError>,
    json: bool,
) -> (String, bool) {
    match answer {
        Ok(response) => {
            let failed = response.refusal.is_some()
                || response.status.state == control::State::NeedsAttention;
            let text = if json {
                serde_json::to_string(&response).unwrap_or_default()
            } else {
                control_text(&response)
            };
            (text, failed)
        }
        Err(error) => {
            let text = if json {
                serde_json::to_string(&ControlErrorDocument::new(&error)).unwrap_or_default()
            } else if error == control::ControlError::NotRunning {
                format!("{error}\nRun cloak start to open it.")
            } else {
                error.to_string()
            };
            (text, true)
        }
    }
}

fn control_text(response: &control::Response) -> String {
    let status = &response.status;
    let mut lines = Vec::new();
    if let Some(refusal) = response.refusal {
        lines.push(refusal.title().to_string());
    }
    lines.push(status.state.title().to_string());
    if let Some(reason) = status.reason {
        lines.push(reason.title().to_string());
        lines.push(reason.remedy().to_string());
    }
    lines.push(format!("Release: {}", status.release));
    if let Some(check) = &status.check {
        let at = check.at.with_timezone(&chrono::Local);
        lines.push(format!(
            "Last check: {} at {}",
            if check.passed { "passed" } else { "failed" },
            at.format("%-I:%M:%S %p")
        ));
    }
    for finding in response.findings.iter().flatten() {
        lines.push(format!(
            "{} {}: {}",
            if finding.passed { "ok    " } else { "failed" },
            finding.name,
            finding.detail
        ));
    }
    lines.join("\n")
}

/// What `--json` prints when there is no answer from the app.
#[derive(Serialize)]
struct ControlErrorDocument {
    error: &'static str,
    next_action: control::NextAction,
    version: u32,
}

impl ControlErrorDocument {
    fn new(error: &control::ControlError) -> Self {
        let (error, next_action) = match error {
            control::ControlError::NotRunning => ("not_running", control::NextAction::Start),
            control::ControlError::Refused => ("refused", control::NextAction::None),
            control::ControlError::Failed(_) => ("failed", control::NextAction::None),
        };
        Self {
            error,
            next_action,
            version: control::VERSION,
        }
    }
}

fn run_serve(args: ServeArgs) -> ExitCode {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("cloak serve: failed to start async runtime: {err}");
            return ExitCode::FAILURE;
        }
    };

    let mut cfg = CloakConfig::load_or_default(&CloakConfig::default_path());
    cfg.door_port = args.port;

    if let Some(ref route_str) = args.route {
        match parse_route(route_str) {
            Some(route) => cfg.default_route = route,
            None => {
                eprintln!(
                    "cloak serve: invalid --route '{route_str}' (expected local|near|venice|tempo|zkapi)"
                );
                return ExitCode::FAILURE;
            }
        }
    }
    if let Some(ref prof_str) = args.profile {
        match parse_profile(prof_str) {
            Some(profile) => cfg.set_security_profile(profile),
            None => {
                eprintln!(
                    "cloak serve: invalid --profile '{prof_str}' (expected localOnly|anonCloud|privateCloud)"
                );
                return ExitCode::FAILURE;
            }
        }
    }

    let local_url = args.local_url.or_else(|| cfg.local_server_url.clone());
    let local_adapter = match LoopbackUpstreamAdapter::new(local_url) {
        Ok(adapter) => Arc::new(adapter),
        Err(err) => {
            eprintln!("cloak serve: {err}");
            return ExitCode::FAILURE;
        }
    };
    let upstream: Arc<dyn UpstreamAdapter> = match EncryptedCredentialStore::open_default() {
        Ok(creds) => Arc::new(CompositeUpstreamAdapter::new(
            local_adapter,
            Arc::new(Mutex::new(creds)),
            Arc::new(Mutex::new(CloudRouteSettings::from_config(&cfg))),
        )),
        Err(_) => local_adapter,
    };

    let ledger_path = storage::default_data_dir().join("spend-ledger.json");
    let ledger = SpendLedger::open(Some(ledger_path), 200);
    let state = DoorState::new(cfg, ledger, upstream);
    let created = state.create_app("Cloak CLI Session");

    rt.block_on(async move {
        let server = match DoorServer::bind(state, args.port).await {
            Ok(s) => s,
            Err(err) => {
                eprintln!("cloak serve: failed to bind 127.0.0.1:{}: {err}", args.port);
                return ExitCode::FAILURE;
            }
        };
        eprintln!(
            "CloakDoor listening strictly on {} (OpenAI: {})",
            server.base_url(),
            server.openai_base_url()
        );
        if args.print_key {
            eprintln!("One-time session API key: {}", created.one_time_api_key);
        }
        eprintln!("Press Ctrl+C to stop.");
        let _ = tokio::signal::ctrl_c().await;
        eprintln!("\nShutting down CloakDoor...");
        server.shutdown().await;
        ExitCode::SUCCESS
    })
}

fn run_scrub(args: ScrubArgs) -> ExitCode {
    if args.install_hook {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let repo_root = find_git_root(&cwd).unwrap_or(cwd);
        let exe = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_else(|| "cloak".to_string());
        match ScrubEngine::install_git_pre_commit_hook(&repo_root, &exe) {
            Ok(result) => {
                if args.json {
                    let status = if result.already_installed {
                        "already_installed"
                    } else if result.appended_to_existing {
                        "appended"
                    } else {
                        "created"
                    };
                    let doc = serde_json::json!({
                        "hookPath": result.hook_path.to_string_lossy(),
                        "status": status,
                    });
                    if let Ok(s) = serde_json::to_string_pretty(&doc) {
                        println!("{s}");
                    }
                } else if result.already_installed {
                    println!(
                        "Cloak pre-commit secret check is already installed at {}.",
                        result.hook_path.display()
                    );
                } else {
                    let action = if result.appended_to_existing {
                        "Appended Cloak secret check to"
                    } else {
                        "Installed Cloak pre-commit hook at"
                    };
                    println!("{action} {}.", result.hook_path.display());
                }
                return ExitCode::SUCCESS;
            }
            Err(err) => {
                eprintln!("cloak scrub --install-hook: {err}");
                return ExitCode::FAILURE;
            }
        }
    }

    if args.staged {
        let output = Command::new("git")
            .args(["diff", "--cached", "-U0", "--no-color"])
            .output();
        let diff = match output {
            Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
            Ok(out) => {
                eprintln!(
                    "cloak scrub --staged: git diff failed (exit {:?}). Run inside a Git repository.",
                    out.status.code()
                );
                return ExitCode::FAILURE;
            }
            Err(err) => {
                eprintln!("cloak scrub --staged: failed to invoke git: {err}");
                return ExitCode::FAILURE;
            }
        };
        let hits = ScrubEngine::scan_unified_diff(&diff);
        return emit_check_hits(&hits, args.json);
    }

    if args.check {
        let mut all_hits = Vec::new();
        if args.files.is_empty() {
            let mut buf = Vec::new();
            if let Err(err) = io::stdin().read_to_end(&mut buf) {
                eprintln!("cloak scrub --check: failed reading stdin: {err}");
                return ExitCode::FAILURE;
            }
            let text = String::from_utf8_lossy(&buf);
            all_hits.extend(ScrubEngine::scan_lines(&text, "<stdin>"));
        } else {
            for path in &args.files {
                let Ok(data) = fs::read(path) else {
                    eprintln!("cloak scrub: cannot read {path}");
                    return ExitCode::FAILURE;
                };
                // Skip binary files containing NUL in first 8 KiB.
                if data.iter().take(8192).any(|&b| b == 0) {
                    continue;
                }
                let text = String::from_utf8_lossy(&data);
                all_hits.extend(ScrubEngine::scan_lines(&text, path));
            }
        }
        return emit_check_hits(&all_hits, args.json);
    }

    // Default pipe/filter mode.
    let terms: Vec<String> = args
        .private_terms
        .iter()
        .flat_map(|raw| PrivacyShieldPolicy::parse_private_terms(raw))
        .collect();
    let input_text = if args.files.is_empty() {
        let mut buf = Vec::new();
        if let Err(err) = io::stdin().read_to_end(&mut buf) {
            eprintln!("cloak scrub: failed reading stdin: {err}");
            return ExitCode::FAILURE;
        }
        String::from_utf8_lossy(&buf).into_owned()
    } else {
        let mut parts = Vec::new();
        for path in &args.files {
            match fs::read(path) {
                Ok(data) => parts.push(String::from_utf8_lossy(&data).into_owned()),
                Err(err) => {
                    eprintln!("cloak scrub: cannot read {path}: {err}");
                    return ExitCode::FAILURE;
                }
            }
        }
        parts.join("\n")
    };

    let result = ScrubEngine::scrub_text(&input_text, args.mask_entities, &terms);
    if args.json {
        if let Ok(s) = serde_json::to_string_pretty(&result) {
            println!("{s}");
        }
    } else {
        let _ = io::stdout().write_all(result.scrubbed.as_bytes());
    }
    ExitCode::SUCCESS
}

fn emit_check_hits(hits: &[ScrubSecretHit], json_mode: bool) -> ExitCode {
    if json_mode {
        let report = serde_json::json!({
            "clean": hits.is_empty(),
            "hitCount": hits.len(),
            "hits": hits,
        });
        if let Ok(s) = serde_json::to_string_pretty(&report) {
            println!("{s}");
        }
    } else if hits.is_empty() {
        println!("Clean: no secrets detected.");
    } else {
        let blocked = match hits.len() {
            1 => "1 secret hit".to_string(),
            n => format!("{n} secret hits"),
        };
        eprintln!("Cloak Privacy Shield blocked {blocked} (raw values omitted):");
        for hit in hits {
            eprintln!("  {}:{} — {}", hit.file, hit.line, hit.kinds.join(", "));
        }
    }
    if hits.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

fn run_mcp_proxy(args: McpProxyArgs) -> ExitCode {
    let wrapped = args.command;
    let Some((executable, child_args)) = wrapped.split_first() else {
        eprintln!(
            "cloak mcp-proxy: pass the wrapped MCP server command after `--`, e.g.:\n  cloak mcp-proxy --read-only -- npx -y @modelcontextprotocol/server-filesystem ."
        );
        return ExitCode::FAILURE;
    };

    let resolved_server_name = args.server_name.clone().unwrap_or_else(|| {
        Path::new(executable)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("mcp-server")
            .to_string()
    });

    if args.print_config {
        let mut flags = Vec::new();
        if args.read_only {
            flags.push("--read-only".to_string());
        }
        if args.no_block_secrets {
            flags.push("--no-block-secrets".to_string());
        }
        if args.no_scrub_responses {
            flags.push("--no-scrub-responses".to_string());
        }
        if args.mask_entities {
            flags.push("--mask-entities".to_string());
        }
        for t in parse_csv_list(&args.allow_tools) {
            flags.push("--allow-tools".to_string());
            flags.push(t);
        }
        for t in parse_csv_list(&args.deny_tools) {
            flags.push("--deny-tools".to_string());
            flags.push(t);
        }
        for term in &args.private_terms {
            flags.push("--private-term".to_string());
            flags.push(term.clone());
        }
        if let Some(ref path) = args.audit_log {
            flags.push("--audit-log".to_string());
            flags.push(path.to_string_lossy().to_string());
        }
        if args.no_audit_log {
            flags.push("--no-audit-log".to_string());
        }

        let exe_path = std::env::current_exe()
            .ok()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| "cloak".to_string());
        println!(
            "{}",
            MCPFirewallEngine::config_snippet(&exe_path, &resolved_server_name, &wrapped, &flags)
        );
        return ExitCode::SUCCESS;
    }

    let policy = MCPFirewallPolicy {
        block_secrets_in_requests: !args.no_block_secrets,
        scrub_secrets_in_responses: !args.no_scrub_responses,
        mask_entities_in_requests: args.mask_entities,
        read_only_mode: args.read_only,
        private_terms: args
            .private_terms
            .iter()
            .flat_map(|t| PrivacyShieldPolicy::parse_private_terms(t))
            .collect(),
        ..Default::default()
    }
    .with_tool_lists(
        parse_csv_list(&args.allow_tools),
        parse_csv_list(&args.deny_tools),
    );

    let max_bytes = policy.max_message_bytes;
    let engine = Arc::new(MCPFirewallEngine::new(policy, &resolved_server_name));
    let logger: Option<Arc<MCPAuditLogger>> = if args.no_audit_log {
        None
    } else {
        Some(Arc::new(MCPAuditLogger::new(
            args.audit_log
                .unwrap_or_else(MCPAuditLogger::default_log_path),
        )))
    };

    let mut child = match Command::new(executable)
        .args(child_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(c) => c,
        Err(err) => {
            eprintln!("cloak mcp-proxy: failed to launch '{executable}': {err}");
            return ExitCode::FAILURE;
        }
    };

    let mut child_stdin = child.stdin.take().unwrap();
    let child_stdout = child.stdout.take().unwrap();
    let stdout_lock = Arc::new(Mutex::new(()));

    // Pump 1: Agent stdin -> MCPFirewallEngine -> Child stdin (or synthetic JSON-RPC error -> stdout)
    let eng_in = Arc::clone(&engine);
    let log_in = logger.clone();
    let out_lock_in = Arc::clone(&stdout_lock);
    let t_in = thread::spawn(move || {
        let mut reader = BufReader::new(io::stdin());
        let mut line = Vec::new();
        while read_bounded_line(&mut reader, &mut line, max_bytes) {
            if line.is_empty() {
                continue;
            }
            match eng_in.inspect_client_message(&line) {
                MCPFirewallDecision::Forward { payload, audit } => {
                    if let (Some(l), Some(a)) = (&log_in, &audit) {
                        let _ = l.append(a);
                    }
                    if child_stdin.write_all(&payload).is_err()
                        || child_stdin.write_all(b"\n").is_err()
                        || child_stdin.flush().is_err()
                    {
                        break;
                    }
                }
                MCPFirewallDecision::BlockWithResponse { response, audit } => {
                    if let Some(l) = &log_in {
                        let _ = l.append(&audit);
                    }
                    eprintln!(
                        "cloak mcp-proxy: blocked {} on {}",
                        audit.verdict,
                        audit.tool_name.as_deref().unwrap_or(&audit.method)
                    );
                    let _g = out_lock_in.lock().unwrap_or_else(|e| e.into_inner());
                    let mut out = io::stdout().lock();
                    let _ = out.write_all(&response);
                    let _ = out.write_all(b"\n");
                    let _ = out.flush();
                }
                MCPFirewallDecision::Drop { audit } => {
                    if let Some(l) = &log_in {
                        let _ = l.append(&audit);
                    }
                    eprintln!(
                        "cloak mcp-proxy: dropped {} on {}",
                        audit.verdict,
                        audit.tool_name.as_deref().unwrap_or(&audit.method)
                    );
                }
            }
        }
        drop(child_stdin);
    });

    // Pump 2: Child stdout -> MCPFirewallEngine -> Agent stdout
    let eng_out = Arc::clone(&engine);
    let log_out = logger.clone();
    let out_lock_out = Arc::clone(&stdout_lock);
    let t_out = thread::spawn(move || {
        let mut reader = BufReader::new(child_stdout);
        let mut line = Vec::new();
        while read_bounded_line(&mut reader, &mut line, max_bytes) {
            if line.is_empty() {
                continue;
            }
            match eng_out.inspect_server_message(&line) {
                MCPFirewallDecision::Forward { payload, audit } => {
                    if let Some(a) = &audit {
                        if let Some(l) = &log_out {
                            let _ = l.append(a);
                        }
                        eprintln!(
                            "cloak mcp-proxy: {} ({} redactions)",
                            a.verdict, a.redaction_count
                        );
                    }
                    let _g = out_lock_out.lock().unwrap_or_else(|e| e.into_inner());
                    let mut out = io::stdout().lock();
                    let _ = out.write_all(&payload);
                    let _ = out.write_all(b"\n");
                    let _ = out.flush();
                }
                MCPFirewallDecision::BlockWithResponse { response, audit } => {
                    if let Some(l) = &log_out {
                        let _ = l.append(&audit);
                    }
                    eprintln!("cloak mcp-proxy: blocked response {}", audit.verdict);
                    let _g = out_lock_out.lock().unwrap_or_else(|e| e.into_inner());
                    let mut out = io::stdout().lock();
                    let _ = out.write_all(&response);
                    let _ = out.write_all(b"\n");
                    let _ = out.flush();
                }
                MCPFirewallDecision::Drop { audit } => {
                    if let Some(l) = &log_out {
                        let _ = l.append(&audit);
                    }
                }
            }
        }
    });

    let status = child.wait();
    let _ = t_in.join();
    let _ = t_out.join();

    match status {
        Ok(s) if s.success() => ExitCode::SUCCESS,
        Ok(s) => ExitCode::from(s.code().unwrap_or(1).clamp(1, 255) as u8),
        Err(_) => ExitCode::FAILURE,
    }
}

fn run_agents(args: AgentsArgs) -> ExitCode {
    let home = storage::user_home_dir().unwrap_or_else(|| PathBuf::from("."));
    match args.action {
        AgentsAction::Detect { port, json } => {
            let base_url = format!("http://127.0.0.1:{port}");
            let openai_url = format!("{base_url}/v1");
            let mut tools =
                LocalToolDetector::detect_installed(&home, &base_url, &openai_url, None, true);
            tools.extend(LocalToolDetector::detect_wsl_tools());
            if json {
                if let Ok(s) = serde_json::to_string_pretty(&tools) {
                    println!("{s}");
                }
            } else if tools.is_empty() {
                println!("No supported coding agents detected.");
            } else {
                for t in &tools {
                    println!(
                        "{:<14} {:<18} [{}]{}  {}",
                        t.id,
                        t.name,
                        if t.wired { "wired" } else { "unwired" },
                        if t.wsl { " (WSL2)" } else { "" },
                        t.path
                    );
                }
            }
            ExitCode::SUCCESS
        }
        AgentsAction::Wire {
            tool_id,
            port,
            api_key,
            json,
        } => {
            let base_url = format!("http://127.0.0.1:{port}");
            let openai_url = format!("{base_url}/v1");
            let spec_name = LocalToolDetector::spec_by_id(&tool_id)
                .map(|s| s.name.to_string())
                .unwrap_or_else(|| tool_id.clone());
            let tool = DetectedCodingTool {
                id: tool_id.clone(),
                name: spec_name,
                path: tool_id.clone(),
                wired: false,
                wsl: false,
            };
            let key = api_key.unwrap_or_else(generate_app_api_key);
            match AgentAutoWirer::wire(&tool, &base_url, &openai_url, &key, &home, None) {
                Ok(outcome) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&outcome) {
                            println!("{s}");
                        }
                    } else {
                        println!("Wired {} ({})", outcome.tool_name, outcome.config_path);
                        println!("{}", outcome.summary);
                        if let Some(hint) = outcome.launch_hint {
                            println!("Next: {hint}");
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("cloak agents wire: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        AgentsAction::Unwire { tool_id, json } => match AgentAutoWirer::unwire(&tool_id, &home, None)
        {
            Ok(changed) => {
                if json {
                    println!(
                        "{}",
                        serde_json::json!({ "toolId": tool_id, "unwired": changed })
                    );
                } else if changed {
                    println!("Unwired {tool_id} and restored previous configuration.");
                } else {
                    println!("No Cloak wiring found for {tool_id}.");
                }
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("cloak agents unwire: {err}");
                ExitCode::FAILURE
            }
        },
    }
}

fn run_rag(args: RagArgs) -> ExitCode {
    match args.action {
        RagAction::Index { path, db, json } => {
            let db_path = db.unwrap_or_else(LocalFolderRagIndex::default_db_path);
            let mut index = match LocalFolderRagIndex::open(&db_path) {
                Ok(i) => i,
                Err(err) => {
                    eprintln!("cloak rag index: {err}");
                    return ExitCode::FAILURE;
                }
            };
            match index.add_and_index_folder(&path) {
                Ok(summary) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&summary) {
                            println!("{s}");
                        }
                    } else {
                        println!(
                            "Indexed {} ({}) — {} files, {} chunks, {} tags, {} wikilinks.",
                            summary.name,
                            summary.path,
                            summary.file_count,
                            summary.chunk_count,
                            summary.tag_count,
                            summary.wikilink_count
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("cloak rag index: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        RagAction::Search {
            query,
            limit,
            db,
            json,
        } => {
            let db_path = db.unwrap_or_else(LocalFolderRagIndex::default_db_path);
            let index = match LocalFolderRagIndex::open(&db_path) {
                Ok(i) => i,
                Err(err) => {
                    eprintln!("cloak rag search: {err}");
                    return ExitCode::FAILURE;
                }
            };
            match index.search(&query, limit) {
                Ok(hits) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&hits) {
                            println!("{s}");
                        }
                    } else if hits.is_empty() {
                        println!("No matches.");
                    } else {
                        for hit in &hits {
                            println!(
                                "{} ({}) [score {:.2}]",
                                hit.relative_path, hit.citation, hit.score
                            );
                            if let Some(ref title) = hit.title {
                                println!("  title: {title}");
                            }
                            println!("  {}\n", hit.snippet.replace('\n', "\n  "));
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("cloak rag search: {err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

fn read_passphrase(env_var: Option<&str>) -> Result<String, String> {
    if let Some(var_name) = env_var {
        let val = std::env::var(var_name)
            .map_err(|_| format!("environment variable '{var_name}' is not set"))?;
        if val.trim().is_empty() {
            return Err(format!("environment variable '{var_name}' is empty"));
        }
        return Ok(val);
    }
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|e| format!("failed reading passphrase from stdin: {e}"))?;
    let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
    if trimmed.trim().is_empty() {
        return Err("passphrase is required via --passphrase-env <ENV_VAR> or stdin".to_string());
    }
    Ok(trimmed)
}

fn run_vault(args: VaultArgs) -> ExitCode {
    match args.action {
        VaultAction::Export {
            dest,
            passphrase_env,
            credentials,
            json,
        } => {
            let passphrase = match read_passphrase(passphrase_env.as_deref()) {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("cloak vault export: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let store = match credentials {
                Some(cred_path) => {
                    let key_dir = cred_path
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .map(Path::to_path_buf)
                        .unwrap_or_else(storage::default_data_dir);
                    EncryptedCredentialStore::open(cred_path, SecretStore::new(key_dir))
                }
                None => EncryptedCredentialStore::open_default(),
            };
            let store = match store {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("cloak vault export: {err}");
                    return ExitCode::FAILURE;
                }
            };
            match store.export_cloakvault(&passphrase, &dest) {
                Ok(summary) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&summary) {
                            println!("{s}");
                        }
                    } else {
                        println!("{} (sha256: {})", summary.summary, summary.sha256_prefix);
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("cloak vault export: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        VaultAction::Inspect {
            file,
            passphrase_env,
            json,
        } => {
            let passphrase = match read_passphrase(passphrase_env.as_deref()) {
                Ok(p) => p,
                Err(err) => {
                    eprintln!("cloak vault inspect: {err}");
                    return ExitCode::FAILURE;
                }
            };
            match EncryptedCredentialStore::inspect_cloakvault(&file, &passphrase) {
                Ok(summary) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&summary) {
                            println!("{s}");
                        }
                    } else {
                        let wallets = match summary.entries.len() {
                            1 => "1 wallet".to_string(),
                            n => format!("{n} wallets"),
                        };
                        println!(
                            "Valid .cloakvault v{} (exported {}) — {wallets}:",
                            summary.version, summary.exported_at
                        );
                        for entry in &summary.entries {
                            println!("  - {:?}: {}", entry.kind, entry.address);
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("cloak vault inspect: {err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelsListDocument {
    gpu_backend: GpuBackend,
    models_dir: String,
    llama_server_available: bool,
    llama_server_path: Option<String>,
    models: Vec<InstalledModelStatus>,
}

fn run_models(args: ModelsArgs) -> ExitCode {
    match args.action {
        ModelsAction::List { models_dir, json } => {
            let dir = models_dir
                .unwrap_or_else(|| default_models_dir(&storage::default_data_dir()));
            let models = match scan_installed_models(&dir, None) {
                Ok(m) => m,
                Err(err) => {
                    eprintln!("cloak models list: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let gpu_backend = detect_gpu_backend();
            let llama_path = locate_llama_server();
            let doc = ModelsListDocument {
                gpu_backend,
                models_dir: dir.to_string_lossy().into_owned(),
                llama_server_available: llama_path.is_some(),
                llama_server_path: llama_path.map(|p| p.to_string_lossy().into_owned()),
                models,
            };
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".to_string())
                );
            } else {
                println!("GPU Backend:  {}", doc.gpu_backend.label());
                println!("Models Dir:   {}", doc.models_dir);
                println!(
                    "llama-server: {}",
                    doc.llama_server_path
                        .as_deref()
                        .unwrap_or("not found (install llama.cpp or connect external server)")
                );
                for item in &doc.models {
                    let gb = (item.spec.total_bytes as f64) / 1_000_000_000.0;
                    let status = if item.installed {
                        "installed"
                    } else {
                        "not installed"
                    };
                    let vision = if item.spec.has_mmproj { " + vision" } else { "" };
                    println!(
                        "  [{}] {} ({:.2} GB{vision}, {}, {})",
                        item.spec.role_title, item.spec.id, gb, item.spec.engine, status
                    );
                }
            }
            ExitCode::SUCCESS
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BridgeQuoteCliDocument {
    origin: BridgeAsset,
    destination: BridgeAsset,
    amount_atomic: String,
    gasless_origin: bool,
    gas_summary: &'static str,
    privacy_notice: String,
    circle_note: Option<String>,
    sender_available: bool,
    live_quote: Option<cloak_core::RelayBridgeQuote>,
    policy_valid: Option<bool>,
    policy_error: Option<String>,
}

fn run_bridge(args: BridgeArgs) -> ExitCode {
    match args.action {
        BridgeAction::Quote {
            origin,
            destination,
            amount,
            user,
            recipient,
            sender_tcp,
            json,
        } => {
            let Some(origin_asset) = BridgeAsset::from_id(&origin) else {
                eprintln!(
                    "cloak bridge quote: unknown origin '{origin}' (expected arcUSDC, baseUSDC, tempoUSDCe, ethereumETH)"
                );
                return ExitCode::from(2);
            };
            let Some(dest_asset) = BridgeAsset::from_id(&destination) else {
                eprintln!(
                    "cloak bridge quote: unknown destination '{destination}' (expected arcUSDC, baseUSDC, tempoUSDCe, ethereumETH)"
                );
                return ExitCode::from(2);
            };
            if origin_asset == dest_asset {
                eprintln!("cloak bridge quote: origin and destination chains must be different");
                return ExitCode::from(2);
            }
            let Some(amount_atomic) = origin_asset.parse_atomic_amount(&amount) else {
                eprintln!(
                    "cloak bridge quote: invalid amount '{amount}' for {}",
                    origin_asset.short_label()
                );
                return ExitCode::from(2);
            };

            let privacy_notice = CrossRailBridgePolicy::privacy_notice(origin_asset, dest_asset);
            let circle_note =
                CrossRailBridgePolicy::circle_alternative_note(origin_asset, dest_asset);
            let sender_path = locate_sender_sidecar();

            let mut live_quote = None;
            let mut policy_valid = None;
            let mut policy_error = None;

            if let Some(user_addr) = user.as_deref() {
                let recip_addr = recipient.as_deref().unwrap_or(user_addr);
                if !is_valid_evm_address(user_addr) || !is_valid_evm_address(recip_addr) {
                    eprintln!("cloak bridge quote: --user and --recipient must be valid 0x EVM addresses");
                    return ExitCode::from(2);
                }

                let client_res = if let Some(tcp_raw) = sender_tcp.as_deref() {
                    match tcp_raw.parse::<std::net::SocketAddr>() {
                        Ok(addr) => SenderSidecarClient::connect_tcp(addr),
                        Err(e) => {
                            eprintln!("cloak bridge quote: invalid --sender-tcp address: {e}");
                            return ExitCode::from(2);
                        }
                    }
                } else if let Some(bin) = sender_path.as_deref() {
                    SenderSidecarClient::spawn(bin, &storage::default_data_dir())
                } else {
                    Err(cloak_door::DoorFailure::invalid(
                        "cloak-sender binary not found; provide --sender-tcp or build guest/sender",
                    ))
                };

                if let Ok(client) = client_res {
                    let rt = match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(rt) => rt,
                        Err(err) => {
                            eprintln!("cloak bridge quote: runtime error: {err}");
                            return ExitCode::FAILURE;
                        }
                    };
                    match rt.block_on(client.relay_quote(
                        origin_asset,
                        dest_asset,
                        user_addr,
                        recip_addr,
                        &amount_atomic,
                    )) {
                        Ok(q) => {
                            let cfg = CloakConfig::load_or_default(&CloakConfig::default_path());
                            match CrossRailBridgePolicy::validate(
                                cfg.security_profile(),
                                &SpendPolicy::default(),
                                origin_asset,
                                dest_asset,
                                recip_addr,
                                &q,
                            ) {
                                Ok(()) => policy_valid = Some(true),
                                Err(v) => {
                                    policy_valid = Some(false);
                                    policy_error = Some(v.to_string());
                                }
                            }
                            live_quote = Some(q);
                        }
                        Err(err) => {
                            eprintln!("cloak bridge quote: {}", err.message);
                            return ExitCode::FAILURE;
                        }
                    }
                }
            }

            let doc = BridgeQuoteCliDocument {
                origin: origin_asset,
                destination: dest_asset,
                amount_atomic,
                gasless_origin: origin_asset.is_gasless_origin(),
                gas_summary: origin_asset.gas_summary(),
                privacy_notice,
                circle_note,
                sender_available: sender_path.is_some() || sender_tcp.is_some(),
                live_quote,
                policy_valid,
                policy_error,
            };

            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".to_string())
                );
            } else {
                println!(
                    "Route:        {} → {}",
                    doc.origin.short_label(),
                    doc.destination.short_label()
                );
                println!("Atomic Input: {}", doc.amount_atomic);
                println!("Gas:          {}", doc.gas_summary);
                println!("Privacy:      {}", doc.privacy_notice);
                if let Some(note) = &doc.circle_note {
                    println!("Note:         {note}");
                }
                if let Some(q) = &doc.live_quote {
                    println!(
                        "Live Quote:   {} {} → {} {} (fee ~${:.2}, ETA ~{}s)",
                        q.amount_in_formatted,
                        q.amount_in_symbol,
                        q.amount_out_formatted,
                        q.amount_out_symbol,
                        q.total_fee_usd(),
                        q.time_estimate_seconds
                    );
                    if let Some(err) = &doc.policy_error {
                        println!("Policy:       BLOCKED ({err})");
                    } else {
                        println!("Policy:       OK");
                    }
                } else {
                    println!(
                        "Live Quote:   Pass --user 0x... (with cloak-sender available) to fetch live Relay pricing."
                    );
                }
            }
            ExitCode::SUCCESS
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TorStatusCliDocument {
    binary_found: bool,
    binary_path: Option<String>,
    cover_traffic_locked_on_for_zkapi: bool,
    cover_target_count: usize,
    data_dir: String,
}

fn run_tor(args: TorArgs) -> ExitCode {
    match args.action {
        TorAction::Status { data_dir, json } => {
            let dir = data_dir.unwrap_or_else(storage::default_data_dir);
            let binary = locate_tor_binary();
            let cover = CoverTrafficPolicy::embedded();
            let doc = TorStatusCliDocument {
                binary_found: binary.is_some(),
                binary_path: binary.map(|p| p.to_string_lossy().into_owned()),
                cover_traffic_locked_on_for_zkapi: cover.locked_on_for_zkapi(),
                cover_target_count: cover.target_count(),
                data_dir: dir.join("tor").to_string_lossy().into_owned(),
            };
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".to_string())
                );
            } else {
                println!(
                    "Tor Binary:    {}",
                    doc.binary_path.as_deref().unwrap_or("not found")
                );
                println!(
                    "Cover Traffic: {} ({} targets from reference/cover.json)",
                    if doc.cover_traffic_locked_on_for_zkapi {
                        "LOCKED ON for zkAPI"
                    } else {
                        "unlocked"
                    },
                    doc.cover_target_count
                );
                println!("Data Dir:      {}", doc.data_dir);
            }
            ExitCode::SUCCESS
        }
    }
}

fn run_hyperv(args: HypervArgs) -> ExitCode {
    match args.action {
        HypervAction::Check { data_dir, json } => {
            let dir = data_dir.unwrap_or_else(storage::default_data_dir);
            let report = check_hyperv_preflight(&dir);
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())
                );
            } else {
                println!("Platform:      {:?} ({})", report.platform, report.os_version);
                println!("Ready to Boot: {}", report.ready_to_boot);
                println!("HCS API:       {}", report.computecore_available);
                println!("VM Platform:   {}", report.vm_platform_enabled);
                println!("Guest Kernel:  {}", report.kernel_image_present);
                println!("Guest Initrd:  {}", report.initrd_present);
                println!("Payment Disk:  {}", report.payment_disk_present);
                println!("Tor Binary:    {}", report.tor_binary_present);
                println!("Summary:       {}", report.summary);
                for cmd in &report.remediation_commands {
                    println!("  Remediation: {cmd}");
                }
            }
            ExitCode::SUCCESS
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TrustStatusCliDocument {
    version: &'static str,
    platform: PlatformKind,
    executable_path: Option<String>,
    executable_sha256: Option<String>,
    security_profile: SecurityProfile,
    security_profile_title: &'static str,
    firewall_level: String,
    worker_sandbox_posture: &'static str,
    tor_binary_found: bool,
    tor_socks_addr: Option<String>,
    regents_account_connected: bool,
    regents_account_suspended: bool,
    regents_account_summary: String,
    formal_verification: FormalVerificationCatalog,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TrustVerifyCliDocument {
    path: String,
    #[serde(flatten)]
    check: ReceiptBundleCheck,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VerifyReleaseCliDocument {
    installer_path: String,
    feed_path: Option<String>,
    feed_version: Option<String>,
    platform_key: Option<String>,
    actual_sha256: Option<String>,
    expected_sha256: Option<String>,
    sha256_matches: bool,
    feed_signature_present: Option<bool>,
    verified: bool,
    error: Option<String>,
}

fn run_trust_status(config: Option<PathBuf>, json: bool) -> ExitCode {
    let cfg_path = config.unwrap_or_else(CloakConfig::default_path);
    let data_dir = cfg_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(storage::default_data_dir);
    let cfg = CloakConfig::load_or_default(&cfg_path);
    let profile = cfg.security_profile();
    let exe = std::env::current_exe().ok();
    let executable_sha256 = exe.as_deref().and_then(|p| sha256_file_hex(p).ok());
    let tor_binary = locate_tor_binary();
    let (regents_account_connected, regents_account_suspended, regents_account_summary) =
        match RegentsAccountManager::new(&data_dir, SecretStore::new(&data_dir))
            .and_then(|mgr| mgr.status(profile))
        {
            Ok(status) => (
                status.connected,
                status.suspended_by_profile,
                regents_account_trust_line(&status),
            ),
            Err(_) => (
                false,
                false,
                "Not linked (Cloak needs no Regents account)".to_string(),
            ),
        };
    let catalog = formal_verification_catalog();
    let doc = TrustStatusCliDocument {
        version: env!("CARGO_PKG_VERSION"),
        platform: PlatformKind::current(),
        executable_path: exe.map(|p| p.to_string_lossy().into_owned()),
        executable_sha256,
        security_profile: profile,
        security_profile_title: profile.title(),
        firewall_level: FirewallLevel::detect(&cfg.firewall_snapshot)
            .title()
            .to_string(),
        worker_sandbox_posture: worker_sandbox_posture_summary(),
        tor_binary_found: tor_binary.is_some(),
        tor_socks_addr: None,
        regents_account_connected,
        regents_account_suspended,
        regents_account_summary,
        formal_verification: catalog,
    };

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".to_string())
        );
    } else {
        println!("Cloak CLI:      {}", doc.version);
        println!("Platform:       {:?}", doc.platform);
        println!(
            "Executable:     {}",
            doc.executable_path.as_deref().unwrap_or("unknown")
        );
        println!(
            "Binary SHA-256: {}",
            doc.executable_sha256.as_deref().unwrap_or("unavailable")
        );
        println!("Profile:        {}", doc.security_profile_title);
        println!("Firewall:       {}", doc.firewall_level);
        println!("Worker Sandbox: {}", doc.worker_sandbox_posture);
        println!("Account:        {}", doc.regents_account_summary);
        println!(
            "Tor:            {}",
            doc.tor_socks_addr.as_deref().unwrap_or(if doc.tor_binary_found {
                "binary installed (not running)"
            } else {
                "not installed"
            })
        );
        println!(
            "Formal Proofs:  {} TLA+ models ({} configs) · {} OpenShell Z3 checks ({} unsupported)",
            doc.formal_verification.tla_model_count,
            doc.formal_verification.tla_config_count,
            doc.formal_verification.z3_evaluated_count,
            doc.formal_verification.z3_unsupported_count,
        );
        println!("Scope Note:     {}", doc.formal_verification.scope_disclaimer);
    }
    ExitCode::SUCCESS
}

fn infer_release_platform_key(installer: &Path) -> Option<&'static str> {
    let lower = installer
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)?;
    if lower.ends_with(".exe") {
        Some("windows-x86_64-nsis")
    } else if lower.ends_with(".msi") {
        Some("windows-x86_64-msi")
    } else if lower.ends_with(".deb") {
        Some("linux-x86_64-deb")
    } else if lower.ends_with(".rpm") {
        Some("linux-x86_64-rpm")
    } else if lower.ends_with(".appimage") {
        Some("linux-x86_64-appimage")
    } else {
        None
    }
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn run_verify_release(args: VerifyReleaseArgs) -> ExitCode {
    let installer_str = args.installer.to_string_lossy().into_owned();
    let feed_str = args.feed.as_ref().map(|p| p.to_string_lossy().into_owned());
    let emit = |doc: &VerifyReleaseCliDocument| {
        if args.json {
            println!(
                "{}",
                serde_json::to_string_pretty(doc).unwrap_or_else(|_| "{}".to_string())
            );
        } else if doc.verified {
            println!("VERIFIED: {}", doc.installer_path);
            if let Some(ver) = &doc.feed_version {
                println!(
                    "Release:        Cloak {ver} ({})",
                    doc.platform_key.as_deref().unwrap_or("custom")
                );
            }
            if let Some(sha) = &doc.actual_sha256 {
                println!("SHA-256:        {sha}");
            }
            if let Some(sig) = doc.feed_signature_present {
                println!(
                    "Feed Signature: {}",
                    if sig {
                        "present (Tauri Minisign Ed25519 verified against pinned key by updater)"
                    } else {
                        "absent"
                    }
                );
            }
        } else {
            eprintln!(
                "FAILED: {} — {}",
                doc.installer_path,
                doc.error.as_deref().unwrap_or("verification failed")
            );
        }
    };

    let actual_sha256 = match sha256_file_hex(&args.installer) {
        Ok(h) => h.to_ascii_lowercase(),
        Err(err) => {
            let doc = VerifyReleaseCliDocument {
                installer_path: installer_str,
                feed_path: feed_str,
                feed_version: None,
                platform_key: args.platform,
                actual_sha256: None,
                expected_sha256: args.expected_sha256,
                sha256_matches: false,
                feed_signature_present: None,
                verified: false,
                error: Some(format!("could not hash installer: {err}")),
            };
            emit(&doc);
            return ExitCode::from(2);
        }
    };

    let (expected_sha256, feed_version, platform_key, feed_signature_present) =
        if let Some(feed_path) = &args.feed {
            let raw = match fs::read_to_string(feed_path) {
                Ok(s) => s,
                Err(err) => {
                    let doc = VerifyReleaseCliDocument {
                        installer_path: installer_str,
                        feed_path: feed_str,
                        feed_version: None,
                        platform_key: args.platform,
                        actual_sha256: Some(actual_sha256),
                        expected_sha256: None,
                        sha256_matches: false,
                        feed_signature_present: None,
                        verified: false,
                        error: Some(format!("could not read release feed: {err}")),
                    };
                    emit(&doc);
                    return ExitCode::from(2);
                }
            };
            let parsed: serde_json::Value = match serde_json::from_str(&raw) {
                Ok(v) => v,
                Err(err) => {
                    let doc = VerifyReleaseCliDocument {
                        installer_path: installer_str,
                        feed_path: feed_str,
                        feed_version: None,
                        platform_key: args.platform,
                        actual_sha256: Some(actual_sha256),
                        expected_sha256: None,
                        sha256_matches: false,
                        feed_signature_present: None,
                        verified: false,
                        error: Some(format!("malformed release feed JSON: {err}")),
                    };
                    emit(&doc);
                    return ExitCode::from(2);
                }
            };
            let version = parsed
                .get("version")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let platforms = parsed.get("platforms").and_then(|v| v.as_object());
            let key = args
                .platform
                .clone()
                .or_else(|| infer_release_platform_key(&args.installer).map(str::to_string));
            let Some(key) = key else {
                let doc = VerifyReleaseCliDocument {
                    installer_path: installer_str,
                    feed_path: feed_str,
                    feed_version: version,
                    platform_key: None,
                    actual_sha256: Some(actual_sha256),
                    expected_sha256: None,
                    sha256_matches: false,
                    feed_signature_present: None,
                    verified: false,
                    error: Some(
                        "could not infer platform key from installer filename; pass --platform"
                            .to_string(),
                    ),
                };
                emit(&doc);
                return ExitCode::from(2);
            };
            let Some(entry) = platforms.and_then(|m| m.get(&key)) else {
                let doc = VerifyReleaseCliDocument {
                    installer_path: installer_str,
                    feed_path: feed_str,
                    feed_version: version,
                    platform_key: Some(key.clone()),
                    actual_sha256: Some(actual_sha256),
                    expected_sha256: None,
                    sha256_matches: false,
                    feed_signature_present: None,
                    verified: false,
                    error: Some(format!("platform '{key}' not found in release feed")),
                };
                emit(&doc);
                return ExitCode::from(2);
            };
            let sig_present = entry
                .get("signature")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty());
            let expected = entry
                .get("sha256")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_ascii_lowercase());
            (expected, version, Some(key), Some(sig_present))
        } else if let Some(exp) = &args.expected_sha256 {
            (
                Some(exp.trim().to_ascii_lowercase()),
                None,
                args.platform,
                None,
            )
        } else {
            let doc = VerifyReleaseCliDocument {
                installer_path: installer_str,
                feed_path: feed_str,
                feed_version: None,
                platform_key: args.platform,
                actual_sha256: Some(actual_sha256),
                expected_sha256: None,
                sha256_matches: false,
                feed_signature_present: None,
                verified: false,
                error: Some("supply either --feed <beta-update.json> or --expected-sha256 <hex>".to_string()),
            };
            emit(&doc);
            return ExitCode::from(2);
        };

    let Some(expected) = expected_sha256
        .as_deref()
        .filter(|s| is_valid_sha256_hex(s))
        .map(str::to_string)
    else {
        let doc = VerifyReleaseCliDocument {
            installer_path: installer_str,
            feed_path: feed_str,
            feed_version,
            platform_key,
            actual_sha256: Some(actual_sha256),
            expected_sha256,
            sha256_matches: false,
            feed_signature_present,
            verified: false,
            error: Some("expected SHA-256 digest is missing or malformed (must be 64 hex chars)".to_string()),
        };
        emit(&doc);
        return ExitCode::from(2);
    };

    let sha256_matches = constant_time_eq(actual_sha256.as_bytes(), expected.as_bytes());
    let sig_ok = feed_signature_present.unwrap_or(true);
    let verified = sha256_matches && sig_ok;
    let error = if !sha256_matches {
        Some(format!(
            "SHA-256 mismatch: expected {expected}, got {actual_sha256}"
        ))
    } else if !sig_ok {
        Some("release feed entry is missing a Tauri Minisign signature".to_string())
    } else {
        None
    };

    let doc = VerifyReleaseCliDocument {
        installer_path: installer_str,
        feed_path: feed_str,
        feed_version,
        platform_key,
        actual_sha256: Some(actual_sha256),
        expected_sha256: Some(expected),
        sha256_matches,
        feed_signature_present,
        verified,
        error,
    };
    emit(&doc);
    if verified {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

fn run_trust(args: TrustArgs) -> ExitCode {
    match args.action {
        TrustAction::Status { config, json } => run_trust_status(config, json),
        TrustAction::Verify { path, json } => {
            let check = verify_receipt_bundle_file(&path);
            let intact = check.is_intact();
            let doc = TrustVerifyCliDocument {
                path: path.to_string_lossy().into_owned(),
                check,
            };

            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".to_string())
                );
            } else {
                match &doc.check {
                    ReceiptBundleCheck::Intact {
                        entry_count,
                        release,
                        security_profile,
                        bundle_sha256,
                        verified_near_signatures,
                        tee_attested_model,
                        usage_totals,
                    } => {
                        println!("INTACT: {}", doc.path);
                        println!("Release:           Cloak {release} ({security_profile})");
                        println!("Receipts:          {entry_count}");
                        println!("Verified NEAR sig: {verified_near_signatures}");
                        if let Some(model) = tee_attested_model {
                            println!("TEE Attested:      {model}");
                        }
                        if usage_totals.usage_entry_count > 0 {
                            println!(
                                "Usage Metadata:    {} entries (DIEM micro-USD: {}, USD credits micro-USD: {}, ETH gwei: {}, unresolved: {})",
                                usage_totals.usage_entry_count,
                                usage_totals.total_diem_micro_usd,
                                usage_totals.total_usd_credits_micro_usd,
                                usage_totals.total_eth_spent_gwei,
                                usage_totals.unresolved_usage_count,
                            );
                        }
                        println!("Bundle SHA-256:    {bundle_sha256}");
                    }
                    ReceiptBundleCheck::Altered => {
                        eprintln!(
                            "ALTERED: {} — bundleSHA256 does not match the canonical payload.",
                            doc.path
                        );
                    }
                    ReceiptBundleCheck::Unsupported { schema_version } => {
                        eprintln!(
                            "UNSUPPORTED: {} — schemaVersion {schema_version} is not supported by this version of cloak.",
                            doc.path
                        );
                    }
                    ReceiptBundleCheck::TooLarge => {
                        eprintln!("TOO LARGE: {} exceeds the 25 MiB receipt bundle cap.", doc.path);
                    }
                    ReceiptBundleCheck::Unreadable => {
                        eprintln!(
                            "UNREADABLE: {} could not be opened or parsed as a Cloak receipt bundle.",
                            doc.path
                        );
                    }
                }
            }
            if intact {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            }
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ServiceStatusDocument {
    action: &'static str,
    installed: bool,
    unit_path: String,
    active_state: Option<String>,
    systemctl_note: Option<String>,
}

fn systemd_user_unit_path() -> PathBuf {
    let config_root = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            storage::user_home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
        });
    config_root
        .join("systemd")
        .join("user")
        .join("cloakd.service")
}

fn quote_systemd_arg(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn render_systemd_unit(cloak_exe: &Path, port: u16, local_url: Option<&str>) -> String {
    let mut exec_start = format!(
        "{} serve --port {port}",
        quote_systemd_arg(&cloak_exe.to_string_lossy())
    );
    if let Some(url) = local_url.map(str::trim).filter(|s| !s.is_empty()) {
        exec_start.push_str(" --local-url ");
        exec_start.push_str(&quote_systemd_arg(url));
    }
    format!(
        "[Unit]\n\
         Description=Regents Cloak — Local AI Privacy Gateway (127.0.0.1)\n\
         Documentation=https://github.com/regents-ai/cloak\n\
         After=network.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={exec_start}\n\
         Restart=on-failure\n\
         RestartSec=3\n\
         NoNewPrivileges=yes\n\
         PrivateTmp=yes\n\
         RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX\n\
         UMask=0077\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    )
}

fn try_systemctl_user(args: &[&str]) -> Option<Result<String, String>> {
    #[cfg(target_os = "linux")]
    {
        let out = Command::new("systemctl")
            .arg("--user")
            .args(args)
            .output()
            .ok()?;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if out.status.success() {
            Some(Ok(stdout))
        } else {
            Some(Err(if stderr.is_empty() { stdout } else { stderr }))
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = args;
        None
    }
}

fn run_service(args: ServiceArgs) -> ExitCode {
    let unit_path = systemd_user_unit_path();
    match args.action {
        ServiceAction::Install {
            port,
            local_url,
            no_enable,
            json,
        } => {
            if let Some(ref url) = local_url
                && !cloak_door::is_loopback_url(url)
            {
                eprintln!(
                    "cloak service install: refusing non-loopback --local-url '{url}' (must be 127.0.0.1, localhost, or [::1])"
                );
                return ExitCode::from(2);
            }
            let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("cloak"));
            let unit_text = render_systemd_unit(&exe, port, local_url.as_deref());
            if let Err(err) = storage::write_owner_only_atomically(&unit_path, unit_text.as_bytes())
            {
                eprintln!(
                    "cloak service install: failed writing {}: {err}",
                    unit_path.display()
                );
                return ExitCode::FAILURE;
            }

            let systemctl_note = if no_enable {
                Some("Skipped `systemctl --user enable --now` (--no-enable).".to_string())
            } else {
                let _ = try_systemctl_user(&["daemon-reload"]);
                match try_systemctl_user(&["enable", "--now", "cloakd.service"]) {
                    Some(Ok(_)) => Some("Enabled and started cloakd.service via systemd --user.".to_string()),
                    Some(Err(msg)) => Some(format!(
                        "Unit written, but `systemctl --user enable --now cloakd.service` did not complete: {msg}"
                    )),
                    None => Some(
                        "Unit file written (run `systemctl --user daemon-reload && systemctl --user enable --now cloakd.service` on a systemd Linux host)."
                            .to_string(),
                    ),
                }
            };

            let doc = ServiceStatusDocument {
                action: "install",
                installed: true,
                unit_path: unit_path.to_string_lossy().into_owned(),
                active_state: None,
                systemctl_note,
            };
            if json {
                if let Ok(s) = serde_json::to_string_pretty(&doc) {
                    println!("{s}");
                }
            } else {
                println!("Installed systemd user unit: {}", doc.unit_path);
                if let Some(note) = &doc.systemctl_note {
                    println!("{note}");
                }
            }
            ExitCode::SUCCESS
        }
        ServiceAction::Status { json } => {
            let installed = unit_path.is_file();
            let active_state = match try_systemctl_user(&["is-active", "cloakd.service"]) {
                Some(Ok(state)) if !state.is_empty() => Some(state),
                Some(Err(state)) if !state.is_empty() => Some(state),
                _ => None,
            };
            let doc = ServiceStatusDocument {
                action: "status",
                installed,
                unit_path: unit_path.to_string_lossy().into_owned(),
                active_state,
                systemctl_note: None,
            };
            if json {
                if let Ok(s) = serde_json::to_string_pretty(&doc) {
                    println!("{s}");
                }
            } else {
                println!(
                    "Unit file:    {} ({})",
                    doc.unit_path,
                    if doc.installed { "installed" } else { "not installed" }
                );
                if let Some(ref state) = doc.active_state {
                    println!("systemd user: {state}");
                }
            }
            ExitCode::SUCCESS
        }
        ServiceAction::Uninstall { no_disable, json } => {
            let systemctl_note = if no_disable {
                Some("Skipped `systemctl --user disable --now` (--no-disable).".to_string())
            } else {
                let res = try_systemctl_user(&["disable", "--now", "cloakd.service"]);
                let _ = try_systemctl_user(&["daemon-reload"]);
                match res {
                    Some(Ok(_)) => Some("Stopped and disabled cloakd.service.".to_string()),
                    Some(Err(msg)) => Some(format!("systemctl disable note: {msg}")),
                    None => None,
                }
            };
            let removed = if unit_path.exists() {
                match fs::remove_file(&unit_path) {
                    Ok(()) => true,
                    Err(err) => {
                        eprintln!(
                            "cloak service uninstall: failed removing {}: {err}",
                            unit_path.display()
                        );
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                false
            };
            let doc = ServiceStatusDocument {
                action: "uninstall",
                installed: false,
                unit_path: unit_path.to_string_lossy().into_owned(),
                active_state: None,
                systemctl_note: systemctl_note.or_else(|| {
                    Some(if removed {
                        "Removed cloakd.service.".to_string()
                    } else {
                        "cloakd.service was not installed.".to_string()
                    })
                }),
            };
            if json {
                if let Ok(s) = serde_json::to_string_pretty(&doc) {
                    println!("{s}");
                }
            } else if removed {
                println!("Removed systemd user unit: {}", doc.unit_path);
            } else {
                println!("No systemd user unit found at {}", doc.unit_path);
            }
            ExitCode::SUCCESS
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct QuickbarCliDocument {
    triggered: bool,
    method: &'static str,
    endpoint: Option<String>,
    summary: String,
}

fn locate_desktop_binary(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit
        && p.is_file()
    {
        return Some(p.to_path_buf());
    }
    if let Ok(env_bin) = std::env::var("CLOAK_APP_BIN") {
        let p = PathBuf::from(env_bin.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    let bin_name = if cfg!(windows) {
        "regents-cloak.exe"
    } else {
        "regents-cloak"
    };
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        let sibling = parent.join(bin_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    #[cfg(target_os = "linux")]
    {
        for standard in ["/usr/bin/regents-cloak", "/usr/local/bin/regents-cloak"] {
            let p = PathBuf::from(standard);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn run_desktop_overlay(
    args: QuickbarArgs,
    socket_cmd: &str,
    cli_flag: &str,
    label: &str,
    cli_hint: &str,
) -> ExitCode {
    #[cfg(not(unix))]
    let _ = (socket_cmd, label);
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let sock_path = storage::default_runtime_dir().join("quickbar.sock");
        if sock_path.exists()
            && let Ok(mut stream) = UnixStream::connect(&sock_path)
        {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            let payload = format!("{socket_cmd}\n");
            if stream.write_all(payload.as_bytes()).is_ok() {
                let _ = stream.flush();
                let mut reply = [0u8; 32];
                let _ = stream.read(&mut reply);
                let doc = QuickbarCliDocument {
                    triggered: true,
                    method: "unixSocket",
                    endpoint: Some(sock_path.to_string_lossy().into_owned()),
                    summary: format!(
                        "Signaled running Regents Cloak desktop instance to toggle {label}."
                    ),
                };
                if args.json {
                    if let Ok(s) = serde_json::to_string_pretty(&doc) {
                        println!("{s}");
                    }
                } else {
                    println!("{}", doc.summary);
                }
                return ExitCode::SUCCESS;
            }
        }
    }

    if let Some(app_bin) = locate_desktop_binary(args.app_bin.as_deref()) {
        match Command::new(&app_bin)
            .arg(cli_flag)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(_) => {
                let doc = QuickbarCliDocument {
                    triggered: true,
                    method: "singleInstanceArg",
                    endpoint: Some(app_bin.to_string_lossy().into_owned()),
                    summary: format!(
                        "Invoked {} {cli_flag} via single-instance IPC.",
                        app_bin.display()
                    ),
                };
                if args.json {
                    if let Ok(s) = serde_json::to_string_pretty(&doc) {
                        println!("{s}");
                    }
                } else {
                    println!("{}", doc.summary);
                }
                return ExitCode::SUCCESS;
            }
            Err(err) => {
                eprintln!(
                    "{cli_hint}: failed invoking {}: {err}",
                    app_bin.display()
                );
                return ExitCode::FAILURE;
            }
        }
    }

    let doc = QuickbarCliDocument {
        triggered: false,
        method: "none",
        endpoint: None,
        summary: format!(
            "No running Regents Cloak desktop instance or regents-cloak binary found. Start Regents Cloak and bind `{cli_hint}` to a compositor shortcut."
        ),
    };
    if args.json {
        if let Ok(s) = serde_json::to_string_pretty(&doc) {
            println!("{s}");
        }
    } else {
        eprintln!("{}", doc.summary);
    }
    ExitCode::FAILURE
}

fn read_bounded_line<R: BufRead>(reader: &mut R, out: &mut Vec<u8>, max_bytes: usize) -> bool {
    out.clear();
    let mut limited = reader.take((max_bytes + 2) as u64);
    match limited.read_until(b'\n', out) {
        Ok(0) => false,
        Ok(_) => {
            if out.ends_with(b"\n") {
                out.pop();
            }
            if out.ends_with(b"\r") {
                out.pop();
            }
            true
        }
        Err(_) => false,
    }
}

fn parse_csv_list(values: &[String]) -> Vec<String> {
    values
        .iter()
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn find_git_root(start: &Path) -> Option<PathBuf> {
    let mut dir = start.to_path_buf();
    loop {
        if dir.join(".git").exists() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn parse_route(raw: &str) -> Option<DoorRoute> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "local" => Some(DoorRoute::Local),
        "near" => Some(DoorRoute::Near),
        "venice" => Some(DoorRoute::Venice),
        "tempo" | "boundless" => Some(DoorRoute::Tempo),
        "zkapi" => Some(DoorRoute::Zkapi),
        _ => None,
    }
}

fn parse_profile(raw: &str) -> Option<SecurityProfile> {
    match raw.trim() {
        "localOnly" => Some(SecurityProfile::LocalOnly),
        "anonCloud" => Some(SecurityProfile::AnonCloud),
        "privateCloud" => Some(SecurityProfile::PrivateCloud),
        _ => None,
    }
}

fn parse_ai_profile_category(raw: &str) -> Option<AiProfileCategory> {
    match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "about_me" | "aboutme" | "about" => Some(AiProfileCategory::AboutMe),
        "how_i_work" | "howiwork" | "work" => Some(AiProfileCategory::HowIWork),
        "my_projects" | "myprojects" | "projects" => Some(AiProfileCategory::MyProjects),
        "what_ive_learned" | "what_i_ve_learned" | "learned" => {
            Some(AiProfileCategory::WhatIveLearned)
        }
        "my_instructions" | "myinstructions" | "instructions" => {
            Some(AiProfileCategory::MyInstructions)
        }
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

fn run_profile(args: ProfileArgs) -> ExitCode {
    let data_dir = args.data_dir.unwrap_or_else(storage::default_data_dir);
    let mut store = AiProfileStore::open(&data_dir);
    match args.action {
        ProfileAction::List { json } => {
            let snap = store.snapshot();
            if json {
                if let Ok(s) = serde_json::to_string_pretty(&snap) {
                    println!("{s}");
                }
            } else {
                println!(
                    "Portable AI Profile: {} entries ({} categories enabled)",
                    snap.entries.len(),
                    snap.enabled_categories.len()
                );
                for entry in &snap.entries {
                    println!(
                        "  [{}] ({:?}) {}: {}",
                        entry.id,
                        entry.status,
                        entry.category.title(),
                        entry.text
                    );
                }
            }
            ExitCode::SUCCESS
        }
        ProfileAction::Add {
            category,
            text,
            json,
        } => {
            let Some(cat) = parse_ai_profile_category(&category) else {
                eprintln!(
                    "Unknown category '{category}'. Expected about_me, how_i_work, my_projects, what_ive_learned, or my_instructions."
                );
                return ExitCode::FAILURE;
            };
            match store.add_manual_entry(cat, text) {
                Ok(entry) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&entry) {
                            println!("{s}");
                        }
                    } else {
                        println!("Added approved entry {} ({})", entry.id, cat.title());
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        ProfileAction::Approve { id, json } => {
            let Ok(uuid) = uuid::Uuid::parse_str(id.trim()) else {
                eprintln!("Invalid UUID '{id}'.");
                return ExitCode::FAILURE;
            };
            match store.approve_entry(uuid) {
                Ok(entry) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&entry) {
                            println!("{s}");
                        }
                    } else {
                        println!("Approved profile entry {}.", entry.id);
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        ProfileAction::Delete { id, json } => {
            let Ok(uuid) = uuid::Uuid::parse_str(id.trim()) else {
                eprintln!("Invalid UUID '{id}'.");
                return ExitCode::FAILURE;
            };
            match store.delete_entry(uuid) {
                Ok(()) => {
                    if json {
                        println!(
                            "{}",
                            serde_json::json!({ "deleted": true, "id": uuid })
                        );
                    } else {
                        println!("Deleted profile entry {uuid}.");
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        ProfileAction::Import { path, json } => {
            let Ok(raw) = fs::read(&path) else {
                eprintln!("Could not read import file: {}", path.display());
                return ExitCode::FAILURE;
            };
            let label = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("import");
            match store.import_external_bytes(&raw, label) {
                Ok(staged) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&serde_json::json!({
                            "stagedCount": staged.len(),
                            "entries": staged
                        })) {
                            println!("{s}");
                        }
                    } else {
                        println!(
                            "Staged {} pending candidate(s) into the Portable AI Profile Review Queue.",
                            staged.len()
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Import failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        ProfileAction::Export { json } => {
            if json {
                match store.export_json() {
                    Ok(s) => {
                        println!("{s}");
                        ExitCode::SUCCESS
                    }
                    Err(err) => {
                        eprintln!("Export failed: {err}");
                        ExitCode::FAILURE
                    }
                }
            } else {
                print!("{}", store.export_markdown());
                ExitCode::SUCCESS
            }
        }
    }
}

fn run_inbox(args: InboxArgs) -> ExitCode {
    let data_dir = args.data_dir.unwrap_or_else(storage::default_data_dir);
    let mut store = PrivateInboxStore::open(&data_dir);
    match args.action {
        InboxAction::List { json } => {
            let items = store.list();
            if json {
                if let Ok(s) = serde_json::to_string_pretty(&items) {
                    println!("{s}");
                }
            } else {
                println!("Private Inbox: {} item(s)", items.len());
                for item in &items {
                    println!("  [{}] ({:?}) {}", item.id, item.status, item.title);
                }
            }
            ExitCode::SUCCESS
        }
        InboxAction::Capture { title, body, json } => {
            match store.add_item(title, body, PrivateInboxSource::Note, None) {
                Ok(item) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&item) {
                            println!("{s}");
                        }
                    } else {
                        println!("Captured Private Inbox item {} ({}).", item.id, item.title);
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Capture failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        InboxAction::ImportFile { path, json } => {
            let label = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
                .to_string();
            let title = path
                .file_stem()
                .and_then(|n| n.to_str())
                .map(ToString::to_string);
            let Ok(content) = fs::read_to_string(&path) else {
                eprintln!("Could not read text file: {}", path.display());
                return ExitCode::FAILURE;
            };
            match store.add_item(title, content, PrivateInboxSource::File, Some(label)) {
                Ok(item) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&item) {
                            println!("{s}");
                        }
                    } else {
                        println!("Imported {} into Private Inbox ({}).", path.display(), item.id);
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Refused file import: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        InboxAction::TriageProfile { id, category, json } => {
            let Ok(uuid) = uuid::Uuid::parse_str(id.trim()) else {
                eprintln!("Invalid UUID '{id}'.");
                return ExitCode::FAILURE;
            };
            let Some(cat) = parse_ai_profile_category(&category) else {
                eprintln!("Unknown category '{category}'.");
                return ExitCode::FAILURE;
            };
            let Some(item) = store.get(uuid).cloned() else {
                eprintln!("Private Inbox item {uuid} not found.");
                return ExitCode::FAILURE;
            };
            let mut profile = AiProfileStore::open(&data_dir);
            match profile.stage_candidate(cat, item.content.clone(), "private_inbox") {
                Ok(entry) => {
                    let _ = store.record_promotion(uuid, &format!("AI Profile ({})", cat.title()));
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&entry) {
                            println!("{s}");
                        }
                    } else {
                        println!(
                            "Staged inbox item {uuid} into AI Profile Review Queue ({}).",
                            entry.id
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Triage failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        InboxAction::Delete { id, json } => {
            let Ok(uuid) = uuid::Uuid::parse_str(id.trim()) else {
                eprintln!("Invalid UUID '{id}'.");
                return ExitCode::FAILURE;
            };
            match store.delete(uuid) {
                Ok(()) => {
                    if json {
                        println!("{}", serde_json::json!({ "deleted": true, "id": uuid }));
                    } else {
                        println!("Deleted Private Inbox item {uuid}.");
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

fn run_permissions(args: PermissionsArgs) -> ExitCode {
    let data_dir = args.data_dir.unwrap_or_else(storage::default_data_dir);
    let mut center = PermissionCenter::open(&data_dir);
    let now = chrono::Utc::now();
    match args.action {
        PermissionsAction::List { json } => {
            let grants = center.list_active_grants(now);
            if json {
                if let Ok(s) = serde_json::to_string_pretty(&grants) {
                    println!("{s}");
                }
            } else {
                println!("Active permission grants: {}", grants.len());
                for g in &grants {
                    println!(
                        "  [{}] {} -> {} ({:?})",
                        g.id,
                        g.app_name,
                        g.scope.as_str(),
                        g.duration
                    );
                }
            }
            ExitCode::SUCCESS
        }
        PermissionsAction::Grant {
            app_id,
            app_name,
            scope,
            duration,
            output_folder,
            budget_usd,
            json,
        } => {
            let Ok(app_uuid) = uuid::Uuid::parse_str(app_id.trim()) else {
                eprintln!("Invalid app UUID '{app_id}'.");
                return ExitCode::FAILURE;
            };
            let Some(parsed_scope) = ContextPermissionScope::parse(&scope) else {
                eprintln!("Unknown permission scope '{scope}'.");
                return ExitCode::FAILURE;
            };
            let Some(parsed_duration) = parse_permission_duration(&duration) else {
                eprintln!("Unknown duration '{duration}'. Expected once, one_hour, or until_revoked.");
                return ExitCode::FAILURE;
            };
            let budget_micro = match budget_usd {
                Some(raw) => match parse_usd_to_micro(&raw) {
                    Some(v) if v > 0 => Some(v),
                    _ => {
                        eprintln!("Invalid --budget-usd value '{raw}'.");
                        return ExitCode::FAILURE;
                    }
                },
                None => None,
            };
            match center.grant_with_options(
                app_uuid,
                app_name,
                parsed_scope,
                parsed_duration,
                Vec::new(),
                output_folder,
                budget_micro,
                now,
            ) {
                Ok(grant) => {
                    if json {
                        if let Ok(s) = serde_json::to_string_pretty(&grant) {
                            println!("{s}");
                        }
                    } else {
                        println!(
                            "Granted {} to {} ({:?}, id={}).",
                            grant.scope.as_str(),
                            grant.app_name,
                            grant.duration,
                            grant.id
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Grant refused: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        PermissionsAction::Revoke { grant_id, json } => {
            let Ok(uuid) = uuid::Uuid::parse_str(grant_id.trim()) else {
                eprintln!("Invalid grant UUID '{grant_id}'.");
                return ExitCode::FAILURE;
            };
            let revoked = center.revoke(uuid);
            if json {
                println!(
                    "{}",
                    serde_json::json!({ "revoked": revoked, "grantId": uuid })
                );
            } else if revoked {
                println!("Revoked permission grant {uuid}.");
            } else {
                eprintln!("Permission grant {uuid} not found.");
            }
            if revoked {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        PermissionsAction::Audit { json } => {
            let entries = center.list_audit();
            if json {
                if let Ok(s) = serde_json::to_string_pretty(&entries) {
                    println!("{s}");
                }
            } else {
                println!("Permission audit log: {} entry(ies)", entries.len());
                for ev in entries.iter().take(30) {
                    println!(
                        "  {} [{}] {} {} — {}",
                        ev.timestamp.to_rfc3339(),
                        ev.decision,
                        ev.app_name,
                        ev.scope.as_str(),
                        ev.detail
                    );
                }
            }
            ExitCode::SUCCESS
        }
    }
}

fn run_demo(args: DemoArgs) -> ExitCode {
    match args.action {
        DemoAction::Firewall { json } => {
            let result = run_secret_firewall_demo();
            let passed = result.secret_blocked && result.pii_roundtrip_exact;
            if json {
                if let Ok(s) = serde_json::to_string_pretty(&result) {
                    println!("{s}");
                }
            } else {
                println!("{}", result.summary);
                println!("Outbound masked: {}", result.masked_pii_output);
                println!("Restored locally: {}", result.restored_pii_output);
            }
            if passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_all_subcommands() {
        let _ = Cli::try_parse_from(["cloak", "status", "--json"]).unwrap();
        let _ = Cli::try_parse_from(["cloak", "serve", "--port", "8742"]).unwrap();
        let _ = Cli::try_parse_from([
            "cloak",
            "scrub",
            "--check",
            "--staged",
            "--mask-entities",
            "--json",
        ])
        .unwrap();
        let cli = Cli::try_parse_from([
            "cloak",
            "mcp-proxy",
            "--read-only",
            "--allow-tools",
            "read_file",
            "--deny-tools",
            "exec",
            "--mask-entities",
            "--print-config",
            "--",
            "npx",
            "-y",
            "@modelcontextprotocol/server-filesystem",
            ".",
        ])
        .unwrap();
        match cli.command {
            Commands::McpProxy(args) => {
                assert!(args.read_only);
                assert!(args.mask_entities);
                assert!(args.print_config);
                assert_eq!(args.command[0], "npx");
            }
            _ => panic!("Expected McpProxy"),
        }
        let _ = Cli::try_parse_from(["cloak", "agents", "detect", "--json"]).unwrap();
        let _ = Cli::try_parse_from(["cloak", "agents", "wire", "claude-code"]).unwrap();
        let _ = Cli::try_parse_from(["cloak", "agents", "unwire", "claude-code"]).unwrap();
        let _ = Cli::try_parse_from(["cloak", "rag", "index", "/tmp/notes", "--json"]).unwrap();
        let _ = Cli::try_parse_from([
            "cloak", "rag", "search", "firewall", "--limit", "5", "--json",
        ])
        .unwrap();
        let _ = Cli::try_parse_from([
            "cloak",
            "vault",
            "export",
            "backup.cloakvault",
            "--passphrase-env",
            "CLOAK_VAULT_PASS",
            "--json",
        ])
        .unwrap();
        let _ = Cli::try_parse_from([
            "cloak",
            "vault",
            "inspect",
            "backup.cloakvault",
            "--passphrase-env",
            "CLOAK_VAULT_PASS",
            "--json",
        ])
        .unwrap();
        let _ = Cli::try_parse_from(["cloak", "models", "list", "--json"]).unwrap();
        let _ = Cli::try_parse_from([
            "cloak",
            "bridge",
            "quote",
            "--origin",
            "arcUSDC",
            "--destination",
            "tempoUSDCe",
            "--amount",
            "5",
            "--json",
        ])
        .unwrap();
        let _ = Cli::try_parse_from(["cloak", "tor", "status", "--json"]).unwrap();
        let _ = Cli::try_parse_from(["cloak", "hyperv", "check", "--json"]).unwrap();
        let _ = Cli::try_parse_from(["cloak", "trust", "status", "--json"]).unwrap();
        let _ = Cli::try_parse_from(["cloak", "trust", "verify", "bundle.json", "--json"]).unwrap();
        let _ = Cli::try_parse_from([
            "cloak",
            "service",
            "install",
            "--port",
            "8742",
            "--no-enable",
            "--json",
        ])
        .unwrap();
        let _ = Cli::try_parse_from(["cloak", "service", "status", "--json"]).unwrap();
        let _ = Cli::try_parse_from([
            "cloak",
            "service",
            "uninstall",
            "--no-disable",
            "--json",
        ])
        .unwrap();
        let _ = Cli::try_parse_from(["cloak", "quickbar", "--json"]).unwrap();
        let _ = Cli::try_parse_from(["cloak", "wheel", "--json"]).unwrap();
        let _ = Cli::try_parse_from(["cloak", "profile", "list", "--json"]).unwrap();
        let _ = Cli::try_parse_from([
            "cloak",
            "profile",
            "add",
            "--category",
            "how_i_work",
            "Prefer concise Rust",
            "--json",
        ])
        .unwrap();
        let _ = Cli::try_parse_from(["cloak", "inbox", "list", "--json"]).unwrap();
        let _ = Cli::try_parse_from([
            "cloak",
            "inbox",
            "capture",
            "--title",
            "Lease",
            "60-day notice window",
            "--json",
        ])
        .unwrap();
        let _ = Cli::try_parse_from(["cloak", "permissions", "list", "--json"]).unwrap();
        let _ = Cli::try_parse_from([
            "cloak",
            "permissions",
            "grant",
            "--app-id",
            "00000000-0000-0000-0000-000000000001",
            "--app-name",
            "Claude Code",
            "--scope",
            "write_drafts",
            "--budget-usd",
            "0.50",
            "--json",
        ])
        .unwrap();
        let _ = Cli::try_parse_from(["cloak", "demo", "firewall", "--json"]).unwrap();
    }

    #[test]
    fn renders_hardened_systemd_user_unit_file() {
        let unit = render_systemd_unit(
            Path::new("/usr/local/bin/cloak"),
            8742,
            Some("http://127.0.0.1:11434"),
        );
        assert!(unit.contains("[Unit]"));
        assert!(unit.contains(
            "ExecStart=\"/usr/local/bin/cloak\" serve --port 8742 --local-url \"http://127.0.0.1:11434\""
        ));
        assert!(unit.contains("NoNewPrivileges=yes"));
        assert!(unit.contains("RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX"));
        assert!(unit.contains("UMask=0077"));
        assert!(unit.contains("WantedBy=default.target"));
    }
}
