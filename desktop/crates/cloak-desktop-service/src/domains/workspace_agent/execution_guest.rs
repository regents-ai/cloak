//! Execution-Only Networkless Linux Guest Controller (`PRD §9`):
//! - 3-OS host backends: Apple Virtualization.framework, Windows Hyper-V HCS, Linux KVM/Firecracker.
//! - Pinned-SHA minimal `cpio` + `flate2` initrd assembly & vsock/stdio frame exchange.
//! - ZERO host-shell fallback and ZERO simulated `Passed` status without an observed exit-0 run.

pub mod linux_firecracker;
pub mod manifest;
pub mod windows_hcs;

use chrono::{Duration, Utc};
use cloak_core::agent_home::PolicySnapshot;
use cloak_core::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage,
};
use cloak_core::state::constant_time_eq;
use cloak_core::storage;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration as StdDuration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::{Child, Command};
use uuid::Uuid;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
use self::linux_firecracker::{
    execute_guest, locate_firecracker_binary as locate_host_binary,
    probe_kvm as probe_virtualization,
};
use self::manifest::{
    bundled_manifest_has_matching_linux_vm_pack, default_kernel_file_name,
    expected_service_binary_name, is_valid_sha256_hex, normalize_arch, validate_kernel_magic,
};
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
use self::windows_hcs::{
    execute_guest, locate_hcs_helper_binary as locate_host_binary,
    probe_hcs as probe_virtualization,
};
use super::project_commit::{FileChange, ProjectRoot, sha256_hex};

pub const EXECUTION_GUEST_PROTOCOL_VERSION: u32 = 1;
pub const EXECUTION_GUEST_VSOCK_PORT: u32 = 41370;
pub const SEALED_VM_BOOT_FLOOR_MIB: u64 = 2048;
pub const SEALED_VM_IDLE_FLOOR_MIB: u64 = 512;
pub const WINDOWS_MIN_DYNAMIC_MIB: u64 = 256;
pub const EXECUTION_GUEST_RAM_MIB: u64 = 512;
pub const EXECUTION_GUEST_MAX_STAGE_BYTES: usize = 32 * 1024 * 1024;
pub const EXECUTION_GUEST_MAX_OUTPUT_BYTES: usize = 256 * 1024;
pub const GUEST_REQUEST_MAX_BYTES: usize = 16 << 20;
pub const GUEST_PACKET_MAX_BYTES: usize = 256 << 10;

/// Pinned SHA-256 digests for the macOS Apple Silicon (`arm64`) execution guest only.
pub const PINNED_KERNEL_SHA256: &str =
    "9c37ace54ef7e1919411fd912e9f34d6982ddd7f4c8ef3c8aee56f4c4d70db67";
pub const PINNED_BASE_INITRD_SHA256: &str =
    "8fb4b1911dc26a529ada5780e94320d70e6066d3adcdd938c2d744322fe90b64";
pub const PINNED_SERVICE_SHA256: &str =
    "062449d5bbe9411dec8bc7f898ba704902cba74d057510fa03f9111f5d045c9a";
pub const PINNED_NOTEBOOK_SHA256: &str =
    "61ca36981e2dce79c17c7ba78b2a864e24a7f7a8baf970054c0da7d2efd42b49";

const MISSING_PACK_MSG: &str = "Install the matching Linux execution pack and verified check host to run isolated checks. \
     No command ran — you can still review and apply files.";
const MAX_INITRD_ENTRIES: usize = 65_536;
const MAX_INITRD_SINGLE_ENTRY_BYTES: u64 = 160 << 20;
const MAX_INITRD_TOTAL_BYTES: usize = 256 << 20;
const SESSION_PY: &str = include_str!("../../../../../helpers/macos-check-host/session.py");

pub const fn current_host_supports_isolated_checks() -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64"))
}

pub const fn current_host_has_execution_backend() -> bool {
    cfg!(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ),
        all(target_os = "windows", target_arch = "x86_64"),
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostIsolatedCheckAvailability {
    SupportedReady,
    SupportedNeedsPack,
    SupportedNeedsHostPrereq(String),
    PackNotPublishedYet(String),
    UnsupportedHost(String),
}

impl HostIsolatedCheckAvailability {
    pub const fn is_ready(&self) -> bool {
        matches!(self, Self::SupportedReady)
    }

    pub const fn can_download_pack(&self) -> bool {
        matches!(self, Self::SupportedReady | Self::SupportedNeedsPack)
    }

    pub fn unavailable_message(&self) -> Option<String> {
        match self {
            Self::SupportedReady => None,
            Self::SupportedNeedsPack => Some(format!(
                "No verified execution-only Linux guest pack ({}) is installed yet.",
                ExecutionBackendDescriptor::current().display_name
            )),
            Self::SupportedNeedsHostPrereq(r)
            | Self::PackNotPublishedYet(r)
            | Self::UnsupportedHost(r) => Some(r.clone()),
        }
    }
}

pub fn host_isolated_check_availability(data_dir: &Path) -> HostIsolatedCheckAvailability {
    GuestRuntimeProbe::probe(data_dir).availability()
}

pub fn static_linux_vm_pack_availability() -> HostIsolatedCheckAvailability {
    use HostIsolatedCheckAvailability::*;
    if current_host_supports_isolated_checks()
        || (current_host_has_execution_backend() && bundled_manifest_has_matching_linux_vm_pack())
    {
        return SupportedNeedsPack;
    }
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", arch @ ("x86_64" | "aarch64")) => PackNotPublishedYet(format!(
            "Linux KVM/Firecracker launcher is ready, but the pinned Linux {arch} guest pack is not yet published."
        )),
        ("windows", "x86_64") => PackNotPublishedYet(
            "Windows 11 Hyper-V HCS launcher is ready, but the pinned x64 guest pack and helper are not yet published."
                .into(),
        ),
        ("macos", _) => UnsupportedHost("Apple Silicon macOS (arm64) only on macOS.".into()),
        (os, arch) => UnsupportedHost(format!(
            "No isolated Linux guest backend is available for {os}/{arch}."
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionHostBackendKind {
    MacOsVirtualizationFramework,
    WindowsHyperVHcs,
    LinuxKvmFirecracker,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionBackendDescriptor {
    pub kind: ExecutionHostBackendKind,
    pub host_os: &'static str,
    pub display_name: &'static str,
    pub helper_binary: &'static str,
    pub transport: &'static str,
    pub initramfs_asset: &'static str,
    pub kernel_asset: &'static str,
    pub immutable_base_image: &'static str,
    pub writable_layer_mode: &'static str,
    pub nic_attached: bool,
    pub runs_offline_in_local_only: bool,
    pub separate_from_sealed_guest: bool,
    pub host_shell_fallback_allowed: bool,
    pub prerequisite_note: &'static str,
}

const fn exec_backend(
    kind: ExecutionHostBackendKind,
    identity: (&'static str, &'static str, &'static str, &'static str),
    assets: (&'static str, &'static str, &'static str),
) -> ExecutionBackendDescriptor {
    ExecutionBackendDescriptor {
        kind,
        host_os: identity.0,
        display_name: identity.1,
        helper_binary: identity.2,
        transport: identity.3,
        initramfs_asset: "initrd.gz",
        kernel_asset: assets.0,
        immutable_base_image: assets.1,
        writable_layer_mode: "disposable tmpfs /work (destroyed on exit)",
        nic_attached: false,
        runs_offline_in_local_only: true,
        separate_from_sealed_guest: true,
        host_shell_fallback_allowed: false,
        prerequisite_note: assets.2,
    }
}

impl ExecutionBackendDescriptor {
    pub const ALL: &'static [Self] = &[
        exec_backend(
            ExecutionHostBackendKind::MacOsVirtualizationFramework,
            (
                "macos",
                "Apple Virtualization.framework (arm64 Linux guest)",
                "cloak-check-host",
                "virtio-vsock",
            ),
            (
                "Image",
                "cloak-check-linux-arm64",
                "Requires Apple Silicon macOS with signed Virtualization entitlement and verified arm64 Linux execution pack.",
            ),
        ),
        exec_backend(
            ExecutionHostBackendKind::WindowsHyperVHcs,
            (
                "windows",
                "Windows 11 Hyper-V HCS + AF_HYPERV (x64 Linux guest)",
                "cloak-check-host.exe",
                "AF_HYPERV socket",
            ),
            (
                "Image",
                "cloak-check-linux-amd64",
                "Requires Windows 11 x64 with Hyper-V HCS (computecore.dll), verified \
                 cloak-check-host.exe, and a pinned x64 Linux guest pack (WSL2 is not used).",
            ),
        ),
        exec_backend(
            ExecutionHostBackendKind::LinuxKvmFirecracker,
            (
                "linux",
                "Linux KVM + pinned Firecracker (virtio Linux guest)",
                "firecracker",
                "virtio-vsock",
            ),
            (
                if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
                    "Image"
                } else {
                    "vmlinux"
                },
                if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
                    "cloak-check-linux-arm64"
                } else {
                    "cloak-check-linux-amd64"
                },
                "Requires /dev/kvm read/write access, a pinned firecracker binary, and a \
                 verified matching-architecture Linux guest pack.",
            ),
        ),
    ];

    pub fn current() -> &'static Self {
        &Self::ALL[if cfg!(target_os = "macos") {
            0
        } else if cfg!(target_os = "windows") {
            1
        } else {
            2
        }]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionPackManifest {
    pub pack_id: String,
    pub target_os: String,
    pub target_arch: String,
    pub protocol_version: u32,
    pub signature_verified: bool,
    pub installed: bool,
    pub offline_import_supported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestPackPins {
    pub kernel_sha256: String,
    pub base_initrd_sha256: String,
    pub service_sha256: String,
    pub notebook_sha256: String,
}

impl Default for GuestPackPins {
    fn default() -> Self {
        Self {
            kernel_sha256: PINNED_KERNEL_SHA256.to_owned(),
            base_initrd_sha256: PINNED_BASE_INITRD_SHA256.to_owned(),
            service_sha256: PINNED_SERVICE_SHA256.to_owned(),
            notebook_sha256: PINNED_NOTEBOOK_SHA256.to_owned(),
        }
    }
}

impl GuestPackPins {
    pub fn verify_component(
        path: &Path,
        max_bytes: usize,
        expected_sha256: &str,
        label: &str,
    ) -> Result<Vec<u8>, String> {
        if !is_valid_sha256_hex(expected_sha256) {
            return Err(format!(
                "No valid pinned SHA-256 digest is configured for {label}. No command ran."
            ));
        }
        let expected = expected_sha256.trim().to_ascii_lowercase();
        let bytes = storage::read_bounded_regular_file_if_present(path, max_bytes as u64, label)
            .map_err(|e| format!("Could not read {label}: {e}"))?
            .ok_or_else(|| MISSING_PACK_MSG.to_owned())?;
        let actual = sha256_hex(&bytes);
        if !constant_time_eq(actual.as_bytes(), expected.as_bytes()) {
            return Err(format!(
                "The installed {label} does not match this version of Cloak (expected {}..., got {}...). No command ran.",
                &expected[..12.min(expected.len())],
                &actual[..12.min(actual.len())]
            ));
        }
        Ok(bytes)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckRecipe {
    #[default]
    Find,
    Words,
    Javascript,
    Script,
    Hashes,
    Notebook,
}

impl CheckRecipe {
    pub const ALL: &'static [Self] = &[
        Self::Find,
        Self::Words,
        Self::Javascript,
        Self::Script,
        Self::Hashes,
        Self::Notebook,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Find => "Find text",
            Self::Words => "Word count",
            Self::Javascript => "Check syntax",
            Self::Script => "Run JavaScript",
            Self::Hashes => "File hashes",
            Self::Notebook => "Run notebook",
        }
    }

    pub const fn uses_node(self) -> bool {
        matches!(self, Self::Javascript | Self::Script)
    }

    pub fn default_for_paths(paths: &[String]) -> Self {
        if paths.iter().any(|p| is_javascript(p)) {
            Self::Javascript
        } else if paths.iter().any(|p| p.ends_with("notebook.py")) {
            Self::Notebook
        } else {
            Self::Words
        }
    }

    pub fn command(self, term: &str, names: &[String]) -> Vec<String> {
        let base: &[&str] = match self {
            Self::Find => &["grep", "-nF", "-e", term],
            Self::Words => &["wc", "-w"],
            Self::Hashes => &["sha256sum"],
            Self::Javascript => &["node", "--check"],
            Self::Script => &["node"],
            Self::Notebook => &["notebook", "session.py"],
        };
        let mut parts: Vec<String> = base.iter().map(|s| (*s).to_owned()).collect();
        let mut paths = names.iter().map(|n| format!("./{n}"));
        if self.uses_node() {
            parts.extend(paths.find(|p| is_javascript(p)));
        } else {
            parts.extend(paths);
        }
        parts
    }
}

pub fn is_javascript(path: &str) -> bool {
    matches!(path.rsplit('.').next(), Some("js" | "mjs" | "cjs"))
}

pub fn effective_compare_original(
    recipe: CheckRecipe,
    compare: bool,
    original_names: &[String],
) -> bool {
    compare
        && !original_names.is_empty()
        && (!recipe.uses_node() || original_names.iter().any(|p| is_javascript(p)))
}

pub fn format_command_line(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            if !arg.is_empty()
                && arg
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "./_-".contains(c))
            {
                arg.clone()
            } else {
                format!("'{}'", arg.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckScopeDisclosure {
    pub copied_files: Vec<String>,
    pub full_dependency_set_included: bool,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckReceipt {
    pub snapshot_sha256: String,
    pub image_sha256: String,
    pub elapsed_ms: u64,
    pub exit_code: i32,
    pub timed_out: bool,
    pub output: String,
    pub truncated: bool,
}

impl CheckReceipt {
    pub fn label(&self, recipe: CheckRecipe) -> String {
        if self.timed_out {
            return "Timed out".into();
        }
        match (recipe, self.exit_code) {
            (CheckRecipe::Find, 0) => "Found".into(),
            (CheckRecipe::Find, 1) => "No match".into(),
            (CheckRecipe::Javascript, 0) => "Syntax valid".into(),
            (_, 0) => "Completed".into(),
            (_, n) if n < 0 => "Interrupted".into(),
            (_, n) => format!("Failed · Exit {n}"),
        }
    }

    pub fn passed(&self) -> bool {
        !self.timed_out && self.exit_code == 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckOutcome {
    Complete(CheckReceipt),
    Stopped,
    Unavailable(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckReport {
    pub binding: String,
    pub recipe: CheckRecipe,
    pub scope: CheckScopeDisclosure,
    pub original: Option<(Vec<String>, CheckReceipt)>,
    pub proposed_argv: Vec<String>,
    pub outcome: CheckOutcome,
    #[serde(default)]
    pub sources_changed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fingerprints: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kernel_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_sha256: Option<String>,
    pub completed_at: String,
}

impl CheckReport {
    pub fn label(&self) -> String {
        match &self.outcome {
            CheckOutcome::Complete(after) => {
                let res = after.label(self.recipe);
                match &self.original {
                    Some((_, before)) => {
                        format!(
                            "Original · {}    Proposed · {res}",
                            before.label(self.recipe)
                        )
                    }
                    None => format!("Proposed · {res}"),
                }
            }
            CheckOutcome::Stopped => "Check stopped".into(),
            CheckOutcome::Unavailable(_) => "Check unavailable".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckPlanSummary {
    pub binding: String,
    pub recipe: CheckRecipe,
    pub compare_original: bool,
    pub original_command: Option<String>,
    pub proposed_command: String,
    pub scope: CheckScopeDisclosure,
}

#[derive(Clone, Debug)]
pub struct CheckPlan {
    pub binding: String,
    pub recipe: CheckRecipe,
    pub original_argv: Vec<String>,
    pub proposed_argv: Vec<String>,
    pub compare_original: bool,
    pub scope: CheckScopeDisclosure,
    pub project_root: PathBuf,
    pub project_identity: String,
    pub excluded: BTreeSet<String>,
    pub changes: Vec<FileChange>,
}

fn stage_file(change: &FileChange, before: bool) -> Option<(&str, &str)> {
    let (path, content) = if before {
        (&change.path, change.before.as_ref()?)
    } else {
        (
            change.destination.as_ref().unwrap_or(&change.path),
            change.after.as_ref()?,
        )
    };
    Some((path, &content.text))
}

impl CheckPlan {
    pub fn new(
        binding: String,
        project: &ProjectRoot,
        changes: Vec<FileChange>,
        recipe: CheckRecipe,
        term: &str,
        compare: bool,
    ) -> Self {
        let names = |before| -> Vec<String> {
            changes
                .iter()
                .filter_map(|c| stage_file(c, before).map(|(p, _)| p.to_owned()))
                .collect()
        };
        let (original_names, proposed_names) = (names(true), names(false));
        let compare_original = effective_compare_original(recipe, compare, &original_names);
        let copied_files: Vec<String> = changes
            .iter()
            .filter(|c| c.after.is_some() || compare_original)
            .map(FileChange::label)
            .collect();
        let count = copied_files.len();
        let noun = if count == 1 { "file" } else { "files" };
        Self {
            binding,
            recipe,
            original_argv: recipe.command(term, &original_names),
            proposed_argv: recipe.command(term, &proposed_names),
            compare_original,
            scope: CheckScopeDisclosure {
                copied_files,
                full_dependency_set_included: false,
                summary: format!(
                    "Selected files only ({count} {noun} copied into /work). \
                     Unselected project files and external dependencies are not copied into the isolated Linux guest."
                ),
            },
            project_root: project.path.clone(),
            project_identity: project.identity.clone(),
            excluded: project.excluded.clone(),
            changes,
        }
    }

    pub fn summary(&self) -> CheckPlanSummary {
        CheckPlanSummary {
            binding: self.binding.clone(),
            recipe: self.recipe,
            compare_original: self.compare_original,
            original_command: self
                .compare_original
                .then(|| format_command_line(&self.original_argv)),
            proposed_command: format_command_line(&self.proposed_argv),
            scope: self.scope.clone(),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        let names: Vec<_> = self
            .changes
            .iter()
            .filter_map(|c| stage_file(c, false).map(|(p, _)| p))
            .collect();
        if names.is_empty() {
            return Err("Select at least one file to copy into the isolated guest.".into());
        }
        if self.recipe.uses_node() && !names.iter().copied().any(is_javascript) {
            return Err(
                "Select a JavaScript file (.js, .mjs, .cjs) to run this JavaScript check.".into(),
            );
        }
        if self.recipe == CheckRecipe::Notebook
            && !names
                .iter()
                .any(|p| Path::new(p).file_name().is_some_and(|n| n == "notebook.py"))
        {
            return Err("Select a notebook.py file to run the isolated notebook check.".into());
        }
        (self.proposed_argv.len() >= 2)
            .then_some(())
            .ok_or_else(|| "Selected files do not match this check recipe.".into())
    }

    pub fn fingerprints(&self) -> Vec<(String, String)> {
        self.changes
            .iter()
            .flat_map(|c| [("Original", true), ("Proposed", false)].map(move |(l, b)| (c, l, b)))
            .filter_map(|(c, label, before)| {
                let (path, text) = stage_file(c, before)?;
                Some((format!("{label} · {path}"), sha256_hex(text.as_bytes())))
            })
            .collect()
    }

    fn empty_report(&self, outcome: CheckOutcome) -> CheckReport {
        CheckReport {
            binding: self.binding.clone(),
            recipe: self.recipe,
            scope: self.scope.clone(),
            original: None,
            proposed_argv: self.proposed_argv.clone(),
            outcome,
            sources_changed: false,
            fingerprints: self.fingerprints(),
            kernel_sha256: None,
            service_sha256: None,
            completed_at: Utc::now().to_rfc3339(),
        }
    }

    pub fn unavailable_report(&self, reason: String) -> CheckReport {
        self.empty_report(CheckOutcome::Unavailable(reason))
    }

    /// Executes `Original` (if enabled) and `Proposed` snapshots inside disposable networkless
    /// Linux guests, then verifies post-check whether any source files drifted on disk.
    pub async fn execute_with_progress(
        self,
        data_dir: PathBuf,
        cancel_flag: Arc<AtomicBool>,
        cancel_rx: smol::channel::Receiver<()>,
        on_step: Arc<dyn Fn(String) + Send + Sync>,
    ) -> CheckReport {
        let mut report = self.empty_report(CheckOutcome::Stopped);
        let plan = Arc::new(self);
        report.outcome = plan
            .run_stages(
                &data_dir,
                &mut report,
                (&cancel_flag, &cancel_rx),
                on_step.as_ref(),
            )
            .await
            .unwrap_or_else(CheckOutcome::Unavailable);
        report.completed_at = Utc::now().to_rfc3339();
        if matches!(report.outcome, CheckOutcome::Complete(_)) {
            report.sources_changed = tokio::task::spawn_blocking(move || plan.preflight().is_err())
                .await
                .unwrap_or(true);
        }
        report
    }

    fn preflight(&self) -> Result<(), String> {
        let project = ProjectRoot::open_verified(
            self.project_root.clone(),
            &self.project_identity,
            false,
            self.excluded.clone(),
        )?;
        self.changes.iter().try_for_each(|c| project.preflight(c))
    }

    fn is_cancelled(
        cancel: (&Arc<AtomicBool>, &smol::channel::Receiver<()>),
        ord: Ordering,
    ) -> bool {
        cancel.0.load(ord) || !cancel.1.is_empty()
    }

    async fn run_one_stage(
        &self,
        image: &PreparedGuestImage,
        launcher: &ResolvedHostLauncher,
        before: bool,
        cancel: (&Arc<AtomicBool>, &smol::channel::Receiver<()>),
        on_step: &(dyn Fn(String) + Send + Sync),
    ) -> Result<Option<CheckReceipt>, String> {
        if Self::is_cancelled(cancel, Ordering::Relaxed) {
            return Ok(None);
        }
        let (stage, argv) = if before {
            ("original", self.original_argv.clone())
        } else {
            ("proposed", self.proposed_argv.clone())
        };
        on_step(format!("Starting isolated Linux for {stage} files"));
        let job = GuestJob::from_changes_for_recipe(self.recipe, &self.changes, before, argv)?;
        launcher
            .run_job(image, job, &format!("the {stage} files"), cancel.1, on_step)
            .await
    }

    async fn run_stages(
        self: &Arc<Self>,
        data_dir: &Path,
        report: &mut CheckReport,
        cancel: (&Arc<AtomicBool>, &smol::channel::Receiver<()>),
        on_step: &(dyn Fn(String) + Send + Sync),
    ) -> Result<CheckOutcome, String> {
        if Self::is_cancelled(cancel, Ordering::Relaxed) {
            return Ok(CheckOutcome::Stopped);
        }
        self.validate()?;
        if cfg!(any(test, feature = "fixture-pilot")) {
            return Err(
                "Isolated Linux guest execution is disabled in fixture-pilot / test builds. No command ran."
                    .into(),
            );
        }
        if let Some(reason) = host_isolated_check_availability(data_dir).unavailable_message() {
            return Err(format!("{reason} No command ran."));
        }
        on_step("Verifying files and pinned Linux guest image".into());
        let launcher = ResolvedHostLauncher::resolve(data_dir)?;
        let (plan, dir, cancel_prep) = (
            Arc::clone(self),
            data_dir.to_path_buf(),
            Arc::clone(cancel.0),
        );
        let image = tokio::task::spawn_blocking(move || {
            plan.preflight()?;
            PreparedGuestImage::prepare(&dir, plan.recipe, &cancel_prep)
        })
        .await
        .map_err(|_| "Could not prepare isolated Linux guest.".to_owned())?;
        if Self::is_cancelled(cancel, Ordering::Acquire) {
            return Ok(CheckOutcome::Stopped);
        }
        let image = image?;
        report.kernel_sha256 = Some(image.kernel_sha256.clone());
        report.service_sha256 = Some(image.service_sha256.clone());
        if self.compare_original {
            let Some(baseline) = self
                .run_one_stage(&image, &launcher, true, cancel, on_step)
                .await?
            else {
                return Ok(CheckOutcome::Stopped);
            };
            report.original = Some((self.original_argv.clone(), baseline));
        }
        Ok(self
            .run_one_stage(&image, &launcher, false, cancel, on_step)
            .await?
            .map_or(CheckOutcome::Stopped, CheckOutcome::Complete))
    }
}

#[derive(Serialize)]
struct GuestJobFile {
    path: String,
    text: String,
    hash: String,
}

#[derive(Serialize)]
pub struct GuestJob {
    version: u8,
    pub run: String,
    pub snapshot: String,
    argv: Vec<String>,
    files: Vec<GuestJobFile>,
}

fn make_job_file(path: String, text: String) -> GuestJobFile {
    GuestJobFile {
        hash: sha256_hex(text.as_bytes()),
        path,
        text,
    }
}

impl GuestJob {
    fn from_files(argv: Vec<String>, files: Vec<GuestJobFile>) -> Result<Self, String> {
        let snapshot_bytes =
            serde_json::to_vec(&files).map_err(|e| format!("Could not hash snapshot: {e}"))?;
        Ok(Self {
            version: 1,
            run: Uuid::new_v4().simple().to_string(),
            snapshot: sha256_hex(&snapshot_bytes),
            argv,
            files,
        })
    }

    pub fn notebook(source: String, inputs: Vec<(String, String)>) -> Result<Self, String> {
        let files = [
            ("session.py".to_owned(), SESSION_PY.to_owned()),
            ("notebook.py".to_owned(), source),
        ]
        .into_iter()
        .chain(inputs)
        .map(|(p, t)| make_job_file(p, t))
        .collect();
        Self::from_files(CheckRecipe::Notebook.command("", &[]), files)
    }

    fn from_changes_for_recipe(
        recipe: CheckRecipe,
        changes: &[FileChange],
        before: bool,
        argv: Vec<String>,
    ) -> Result<Self, String> {
        let mut files: Vec<GuestJobFile> = changes
            .iter()
            .filter_map(|c| stage_file(c, before))
            .map(|(name, text)| make_job_file(name.to_owned(), text.to_owned()))
            .collect();
        if files.is_empty() {
            return Err("Select at least one file to copy into the isolated guest.".into());
        }
        if recipe == CheckRecipe::Notebook && !files.iter().any(|f| f.path == "session.py") {
            files.insert(0, make_job_file("session.py".into(), SESSION_PY.into()));
        }
        Self::from_files(argv, files)
    }
}

struct CancellableBytes<'a> {
    bytes: &'a [u8],
    cancel: &'a AtomicBool,
}

impl Read for CancellableBytes<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("Check stopped"));
        }
        Read::read(&mut self.bytes, buf)
    }
}

pub(super) struct ResolvedHostLauncher {
    pub binary: PathBuf,
    #[cfg(any(
        all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ),
        all(target_os = "windows", target_arch = "x86_64"),
    ))]
    pub manifest_path: PathBuf,
}

fn unpublished_pack(linux: bool, arch: &str) -> String {
    if linux {
        format!("Linux guest pack not yet published for {arch}")
    } else {
        "Windows x64 guest pack not yet published".to_owned()
    }
}

fn missing_host_helper(linux: bool) -> String {
    let helper = if linux {
        "firecracker binary"
    } else {
        "cloak-check-host.exe Hyper-V HCS helper"
    };
    format!("{helper} not staged in this build.")
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
impl ResolvedHostLauncher {
    fn probe(data_dir: &Path) -> GuestRuntimeProbe {
        GuestRuntimeProbe {
            has_pack: locate_guest_pack_dir(data_dir).is_some(),
            has_host: locate_helper_binary("cloak-check-host").is_some(),
            has_service: locate_helper_binary("cloak-check-linux-arm64").is_some(),
            has_published_pack: true,
            prereq: ProbePrereqKind::None,
        }
    }

    fn verified_helper(name: &str) -> Result<PathBuf, String> {
        let binary = locate_helper_binary(name).ok_or_else(|| MISSING_PACK_MSG.to_owned())?;
        verify_macos_bundled_helper(&binary, name)?;
        Ok(binary)
    }

    fn resolve(_data_dir: &Path) -> Result<Self, String> {
        Ok(Self {
            binary: Self::verified_helper("cloak-check-host")?,
        })
    }

    fn prepare(
        data_dir: &Path,
        recipe: CheckRecipe,
        cancel: &AtomicBool,
    ) -> Result<PreparedGuestImage, String> {
        let pack_dir =
            locate_guest_pack_dir(data_dir).ok_or_else(|| MISSING_PACK_MSG.to_owned())?;
        let service_path = Self::verified_helper("cloak-check-linux-arm64")?;
        let notebook_path = (recipe == CheckRecipe::Notebook)
            .then(|| locate_helper_binary("cloak-notebook-arm64.cpio"))
            .flatten();
        let spec = GuestInitrdSpec {
            kernel_file_name: "Image",
            initrd_file_name: "initrd.gz",
            target_os: "macos",
            target_arch: "aarch64",
            require_modules: true,
            check_kernel_magic: false,
        };
        PreparedGuestImage::prepare_with_spec(
            recipe,
            &pack_dir,
            &service_path,
            notebook_path.as_deref(),
            &GuestPackPins::default(),
            &spec,
            cancel,
        )
    }

    async fn run_job(
        &self,
        image: &PreparedGuestImage,
        job: GuestJob,
        label: &str,
        cancel_rx: &smol::channel::Receiver<()>,
        on_step: &(dyn Fn(String) + Send + Sync),
    ) -> Result<Option<CheckReceipt>, String> {
        image
            .execute(job, &self.binary, label, cancel_rx, on_step)
            .await
    }
}

#[cfg(any(
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    all(target_os = "windows", target_arch = "x86_64"),
))]
impl ResolvedHostLauncher {
    const HELPER_LABEL: &str = if cfg!(target_os = "linux") {
        "Firecracker VMM"
    } else {
        "Windows Hyper-V check host"
    };

    fn leaf_file_name(rel_path: &str, fallback: &str) -> String {
        Path::new(rel_path)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !matches!(*n, "" | "." | ".."))
            .unwrap_or(fallback)
            .to_owned()
    }

    fn pack_names(pins: &manifest::ResolvedManifestGuestPins) -> (String, String) {
        let kernel = default_kernel_file_name(std::env::consts::OS, std::env::consts::ARCH);
        (
            Self::leaf_file_name(&pins.kernel_rel_path, kernel),
            Self::leaf_file_name(&pins.initrd_rel_path, "initrd.gz"),
        )
    }

    pub(super) fn ensure_live_ready(
        &self,
        backend_name: &str,
        probe_ok: bool,
        unavailable_msg: &str,
    ) -> Result<(), String> {
        if cfg!(any(test, feature = "fixture-pilot")) {
            return Err(format!(
                "{backend_name} execution is disabled in fixture-pilot / test builds. No command ran."
            ));
        }
        manifest::verify_helper_binary_strict(
            &self.binary,
            &self.manifest_path,
            Self::HELPER_LABEL,
        )?;
        if !probe_ok {
            return Err(unavailable_msg.into());
        }
        Ok(())
    }

    pub(super) fn stage_config_json(
        dir: &Path,
        file_name: &str,
        cfg: &serde_json::Value,
        label: &str,
    ) -> Result<PathBuf, String> {
        let path = dir.join(file_name);
        let bytes =
            serde_json::to_vec(cfg).map_err(|e| format!("Could not serialize {label}: {e}"))?;
        write_staged_owner_only(&path, &bytes, &format!("{label} file"))?;
        Ok(path)
    }

    fn locate_service(
        manifest: Option<&manifest::ResolvedManifestGuestPins>,
        default_name: &str,
    ) -> Option<PathBuf> {
        let leaf = manifest.map(|m| Self::leaf_file_name(&m.service_rel_path, default_name));
        let manifest_leaf = leaf.as_deref().unwrap_or(default_name);
        let names: Vec<&str> = if manifest_leaf == default_name {
            vec![default_name]
        } else {
            vec![manifest_leaf, default_name]
        };
        cloak_core::sidecar_integrity::locate_installed_sidecar(
            "CLOAK_CHECK_SERVICE_BIN",
            &names,
            &["", "binaries", "guest", "../Resources", "../Helpers"],
            &["", "binaries", "guest"],
            &[],
            false,
        )
        .and_then(|p| manifest::resolve_non_symlink_path(&p).ok())
    }

    fn probe(data_dir: &Path) -> GuestRuntimeProbe {
        let virt_prereq = probe_virtualization();
        if virt_prereq == ProbePrereqKind::FixtureSkipped {
            return GuestRuntimeProbe::unavailable(virt_prereq);
        }
        let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
        let host_bin = locate_host_binary();
        let manifest = manifest::load_manifest_guest_pins(data_dir, os, arch);
        let service_default = expected_service_binary_name(arch).unwrap_or("");
        let has_published_pack = manifest
            .as_ref()
            .is_some_and(|m| m.has_published_pack_archive);
        let has_pack = match &manifest {
            Some(m) => {
                let (k, i) = Self::pack_names(m);
                locate_guest_pack_dir_for(data_dir, &k, &i)
            }
            None => locate_guest_pack_dir(data_dir),
        }
        .is_some();
        let has_service = !service_default.is_empty()
            && Self::locate_service(manifest.as_ref(), service_default).is_some();
        let prereq = match (&manifest, host_bin.as_deref()) {
            _ if virt_prereq != ProbePrereqKind::None => virt_prereq,
            (None, _) => ProbePrereqKind::ManifestMissingOrUnpinned,
            (_, None) => ProbePrereqKind::HostHelperMissing,
            (Some(m), Some(bin)) => {
                if manifest::verify_helper_binary_strict(bin, &m.manifest_path, Self::HELPER_LABEL)
                    .is_err()
                {
                    ProbePrereqKind::HostHelperUnverified
                } else if !has_service {
                    ProbePrereqKind::ServiceMissing
                } else if !has_pack && !has_published_pack {
                    ProbePrereqKind::PackNotPublished
                } else {
                    ProbePrereqKind::None
                }
            }
        };
        GuestRuntimeProbe {
            has_pack,
            has_host: host_bin.is_some() && prereq != ProbePrereqKind::HostHelperUnverified,
            has_service,
            has_published_pack,
            prereq,
        }
    }

    fn resolve(data_dir: &Path) -> Result<Self, String> {
        let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
        let linux = os == "linux";
        let resolved = manifest::load_manifest_guest_pins(data_dir, os, arch).ok_or_else(|| {
            format!(
                "{} (missing pinned manifest entries).",
                unpublished_pack(linux, arch)
            )
        })?;
        let binary = locate_host_binary().ok_or_else(|| missing_host_helper(linux))?;
        manifest::verify_helper_binary_strict(
            &binary,
            &resolved.manifest_path,
            Self::HELPER_LABEL,
        )?;
        Ok(Self {
            binary,
            manifest_path: resolved.manifest_path,
        })
    }

    fn prepare(
        data_dir: &Path,
        recipe: CheckRecipe,
        cancel: &AtomicBool,
    ) -> Result<PreparedGuestImage, String> {
        let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
        let resolved = manifest::load_manifest_guest_pins(data_dir, os, arch).ok_or_else(|| {
            format!("No pinned {os}/{arch} guest pack manifest entries are configured in this build. No command ran.")
        })?;
        let (kernel_name, initrd_name) = Self::pack_names(&resolved);
        let pack_dir = locate_guest_pack_dir_for(data_dir, &kernel_name, &initrd_name)
            .ok_or_else(|| MISSING_PACK_MSG.to_owned())?;
        let service_name = expected_service_binary_name(arch)
            .ok_or_else(|| format!("Unsupported guest architecture '{arch}'. No command ran."))?;
        let service_path =
            Self::locate_service(Some(&resolved), service_name).ok_or_else(|| {
                format!("Linux guest check service ({service_name}) is not staged in this build.")
            })?;
        let spec = GuestInitrdSpec {
            kernel_file_name: &kernel_name,
            initrd_file_name: &initrd_name,
            target_os: os,
            target_arch: arch,
            require_modules: false,
            check_kernel_magic: true,
        };
        PreparedGuestImage::prepare_with_spec(
            recipe,
            &pack_dir,
            &service_path,
            None,
            &resolved.pins,
            &spec,
            cancel,
        )
    }

    async fn run_job(
        &self,
        image: &PreparedGuestImage,
        job: GuestJob,
        label: &str,
        cancel_rx: &smol::channel::Receiver<()>,
        on_step: &(dyn Fn(String) + Send + Sync),
    ) -> Result<Option<CheckReceipt>, String> {
        execute_guest(image, self, job, label, cancel_rx, on_step).await
    }
}

#[cfg(not(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ),
    all(target_os = "windows", target_arch = "x86_64"),
)))]
impl ResolvedHostLauncher {
    fn probe(_data_dir: &Path) -> GuestRuntimeProbe {
        GuestRuntimeProbe::unavailable(ProbePrereqKind::UnsupportedArch)
    }

    fn unsupported() -> String {
        static_linux_vm_pack_availability()
            .unavailable_message()
            .unwrap_or_else(|| "Unsupported host. No command ran.".into())
    }

    fn resolve(_data_dir: &Path) -> Result<Self, String> {
        Err(Self::unsupported())
    }

    fn prepare(
        _data_dir: &Path,
        _recipe: CheckRecipe,
        _cancel: &AtomicBool,
    ) -> Result<PreparedGuestImage, String> {
        Err(Self::unsupported())
    }

    async fn run_job(
        &self,
        _image: &PreparedGuestImage,
        _job: GuestJob,
        _label: &str,
        _cancel_rx: &smol::channel::Receiver<()>,
        _on_step: &(dyn Fn(String) + Send + Sync),
    ) -> Result<Option<CheckReceipt>, String> {
        let _ = &self.binary;
        Err(Self::unsupported())
    }
}

struct GuestInitrdSpec<'a> {
    kernel_file_name: &'a str,
    initrd_file_name: &'a str,
    target_os: &'a str,
    target_arch: &'a str,
    require_modules: bool,
    check_kernel_magic: bool,
}

fn initrd_wanted_entries(
    recipe: CheckRecipe,
    spec: &GuestInitrdSpec<'_>,
) -> (BTreeSet<String>, BTreeSet<String>, &'static str, bool) {
    let mut required = BTreeSet::from(["usr/bin/busybox".to_owned()]);
    let mut optional = BTreeSet::new();
    let (mods, req_mods): (&[&str], bool) = if spec.target_os.eq_ignore_ascii_case("windows") {
        (
            &["vsock.ko", "hv_sock.ko", "hv_vmbus.ko", "hv_utils.ko"],
            false,
        )
    } else {
        (
            &[
                "virtio-rng.ko",
                "vsock.ko",
                "vmw_vsock_virtio_transport_common.ko",
                "vmw_vsock_virtio_transport.ko",
            ],
            spec.require_modules,
        )
    };
    (if req_mods {
        &mut required
    } else {
        &mut optional
    })
    .extend(mods.iter().map(|m| format!("usr/lib/modules/{m}")));

    let is_x64 = normalize_arch(spec.target_arch) == "x86_64";
    let (lib_dir, ld_so) = if is_x64 {
        ("usr/lib/x86_64-linux-gnu", "usr/lib64/ld-linux-x86-64.so.2")
    } else {
        ("usr/lib/aarch64-linux-gnu", "usr/lib/ld-linux-aarch64.so.1")
    };
    if recipe.uses_node() {
        required.insert("usr/local/bin/node".into());
    }
    if recipe.uses_node() || recipe == CheckRecipe::Notebook {
        required.insert(ld_so.into());
        required.extend(
            ["libc.so.6", "libgcc_s.so.1", "libm.so.6", "libstdc++.so.6"]
                .map(|so| format!("{lib_dir}/{so}")),
        );
        (if is_x64 { &mut optional } else { &mut required })
            .extend(["libdl.so.2", "libpthread.so.0"].map(|so| format!("{lib_dir}/{so}")));
    }
    (required, optional, lib_dir, is_x64)
}

pub(super) fn prepare_owner_only_dir(path: &Path, label: &str) -> Result<(), String> {
    storage::reject_symlink_path(path).map_err(|e| format!("Refused symlinked {label}: {e}"))?;
    storage::make_owner_only_dir(path).map_err(|e| format!("Could not restrict {label}: {e}"))
}

pub(super) async fn run_with_guest_timeout(
    cancel_rx: &smol::channel::Receiver<()>,
    fut: impl std::future::Future<Output = Result<CheckReceipt, String>>,
) -> Result<Option<CheckReceipt>, String> {
    tokio::select! {
        biased;
        _ = cancel_rx.recv() => Ok(None),
        reply = tokio::time::timeout(StdDuration::from_secs(45), fut) => match reply {
            Ok(outcome) => outcome.map(Some),
            Err(_) => Err("The isolated environment took too long. No result was recorded.".into()),
        }
    }
}

pub(super) fn write_staged_owner_only(
    path: &Path,
    bytes: &[u8],
    label: &str,
) -> Result<(), String> {
    use std::io::Write;
    let mut file = storage::create_new_owner_only_file(path)
        .map_err(|e| format!("Could not create {label}: {e}"))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("Could not write {label}: {e}"))
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Check stopped".into());
    }
    Ok(())
}

/// Verified minimal kernel + assembled newc cpio initrd staged in a private `TempDir`.
pub struct PreparedGuestImage {
    folder: tempfile::TempDir,
    kernel_file_name: String,
    kernel_sha256: String,
    service_sha256: String,
    pub(super) digest: String,
}

impl PreparedGuestImage {
    pub fn workdir(&self) -> &Path {
        self.folder.path()
    }

    pub fn kernel_file_name(&self) -> &str {
        &self.kernel_file_name
    }

    pub fn prepare(
        data_dir: &Path,
        recipe: CheckRecipe,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        ResolvedHostLauncher::prepare(data_dir, recipe, cancel)
    }

    fn prepare_with_spec(
        recipe: CheckRecipe,
        pack_dir: &Path,
        service_path: &Path,
        notebook_path: Option<&Path>,
        pins: &GuestPackPins,
        spec: &GuestInitrdSpec<'_>,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        if [spec.kernel_file_name, spec.initrd_file_name]
            .into_iter()
            .any(|n| matches!(n, "" | "." | "..") || n.contains(['/', '\\', '\0']))
        {
            return Err("Refused unsafe guest artifact filename. No command ran.".into());
        }
        let service = GuestPackPins::verify_component(
            service_path,
            8 << 20,
            &pins.service_sha256,
            "Linux check service",
        )?;
        let service_sha256 = pins.service_sha256.trim().to_ascii_lowercase();
        let folder = tempfile::tempdir()
            .map_err(|e| format!("Could not create isolated guest staging folder: {e}"))?;
        prepare_owner_only_dir(folder.path(), "isolated guest staging folder")?;

        let kernel = GuestPackPins::verify_component(
            &pack_dir.join(spec.kernel_file_name),
            64 << 20,
            &pins.kernel_sha256,
            "Linux kernel image",
        )?;
        if spec.check_kernel_magic {
            validate_kernel_magic(&kernel, spec.target_arch)?;
        }
        let kernel_sha256 = pins.kernel_sha256.trim().to_ascii_lowercase();
        write_staged_owner_only(
            &folder.path().join(spec.kernel_file_name),
            &kernel,
            "staged kernel image",
        )?;
        drop(kernel);
        check_cancel(cancel)?;

        let base = GuestPackPins::verify_component(
            &pack_dir.join(spec.initrd_file_name),
            160 << 20,
            &pins.base_initrd_sha256,
            "Linux base initrd",
        )?;
        let (mut required, mut optional, lib_dir, is_x64) = initrd_wanted_entries(recipe, spec);

        let mut files: Vec<(cpio::NewcBuilder, Cursor<Vec<u8>>)> = Vec::new();
        let mut add = |path: &str, mode: u32, bytes: Vec<u8>| {
            files.push((cpio::NewcBuilder::new(path).mode(mode), Cursor::new(bytes)));
        };
        const BASE_DIRS: [&str; 10] = [
            "dev",
            "sys",
            "proc",
            "work",
            "usr",
            "usr/bin",
            "usr/lib",
            "usr/lib/modules",
            "usr/local",
            "usr/local/bin",
        ];
        for dir in BASE_DIRS.into_iter().chain([lib_dir]) {
            add(dir, 0o040755, Vec::new());
        }
        if is_x64 {
            add("usr/lib64", 0o040755, Vec::new());
            add("lib64", 0o120777, b"usr/lib64".to_vec());
        }
        add("tmp", 0o041777, Vec::new());
        add("lib", 0o120777, b"usr/lib".to_vec());
        add("init", 0o100700, service);

        let mut stream = flate2::read::GzDecoder::new(CancellableBytes {
            bytes: &base,
            cancel,
        });
        let (mut entries_seen, mut total_extracted) = (0usize, 0usize);
        while !required.is_empty() || !optional.is_empty() {
            entries_seen += 1;
            if entries_seen > MAX_INITRD_ENTRIES {
                return Err("Base Linux archive exceeded entry safety limit.".into());
            }
            let mut reader = cpio::NewcReader::new(stream)
                .map_err(|e| format!("Could not read base Linux archive: {e}"))?;
            if reader.entry().is_trailer() {
                break;
            }
            let path = reader.entry().name().trim_start_matches("./").to_owned();
            if required.remove(path.as_str()) || optional.remove(path.as_str()) {
                let sz = u64::from(reader.entry().file_size());
                let size_err =
                    || format!("Base archive entry '{path}' exceeded size safety limit.");
                if sz > MAX_INITRD_SINGLE_ENTRY_BYTES {
                    return Err(size_err());
                }
                let mut data = Vec::with_capacity(sz as usize);
                reader
                    .by_ref()
                    .take(MAX_INITRD_SINGLE_ENTRY_BYTES.saturating_add(1))
                    .read_to_end(&mut data)
                    .map_err(|e| format!("Could not extract '{path}' from base archive: {e}"))?;
                if data.len() as u64 > MAX_INITRD_SINGLE_ENTRY_BYTES {
                    return Err(size_err());
                }
                total_extracted = total_extracted.saturating_add(data.len());
                if total_extracted > MAX_INITRD_TOTAL_BYTES {
                    return Err("Extracted base Linux archive exceeded total size cap.".into());
                }
                add(&path, reader.entry().mode(), data);
            }
            stream = reader
                .finish()
                .map_err(|e| format!("Could not advance base Linux archive: {e}"))?;
        }
        drop(base);
        if let Some(missing) = required.first() {
            return Err(if spec.target_os.eq_ignore_ascii_case("macos") {
                MISSING_PACK_MSG.to_owned()
            } else {
                format!("Base Linux initrd is missing required entry '{missing}'. No command ran.")
            });
        }
        check_cancel(cancel)?;

        let mut bytes = cpio::write_cpio(files.into_iter(), Vec::new())
            .map_err(|e| format!("Could not write minimal guest initrd: {e}"))?;
        bytes.resize(bytes.len().next_multiple_of(512), 0);
        check_cancel(cancel)?;
        if recipe == CheckRecipe::Notebook {
            let nb_path = notebook_path.ok_or(
                "The Python notebook pack is missing. Reinstall the matching pack to run this notebook.",
            )?;
            bytes.extend(GuestPackPins::verify_component(
                nb_path,
                128 << 20,
                &pins.notebook_sha256,
                "Python notebook pack",
            )?);
        }
        let digest = sha256_hex(&bytes);
        write_staged_owner_only(&folder.path().join("initrd"), &bytes, "staged guest initrd")?;
        Ok(Self {
            folder,
            kernel_file_name: spec.kernel_file_name.to_owned(),
            kernel_sha256,
            service_sha256,
            digest,
        })
    }

    /// Launches `cloak-check-host` and exchanges length-prefixed JSON vsock frames.
    pub async fn execute(
        &self,
        job: GuestJob,
        helper_path: &Path,
        stage_label: &str,
        cancel_rx: &smol::channel::Receiver<()>,
        on_step: &(dyn Fn(String) + Send + Sync),
    ) -> Result<Option<CheckReceipt>, String> {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        verify_macos_bundled_helper(helper_path, "cloak-check-host")?;
        if !cancel_rx.is_empty() || cancel_rx.is_closed() {
            return Ok(None);
        }
        let mut child = Command::new(helper_path)
            .current_dir(self.workdir())
            .env_clear()
            .args([self.kernel_file_name(), "initrd"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("{MISSING_PACK_MSG} ({e})"))?;
        let stderr_task = child.stderr.take().map(spawn_bounded_stderr_drain);
        let result = run_with_guest_timeout(
            cancel_rx,
            exchange_child_stdio(&mut child, job, &self.digest, stage_label, on_step),
        )
        .await;
        let out = finish_guest_child(&mut child, result).await;
        match out {
            Err(err) => {
                let diag = collect_bounded_stderr(stderr_task).await;
                if diag.is_empty() {
                    Err(err)
                } else {
                    Err(format!("{err} ({diag})"))
                }
            }
            ok => ok,
        }
    }
}

fn spawn_bounded_stderr_drain(
    mut stderr: tokio::process::ChildStderr,
) -> tokio::task::JoinHandle<String> {
    tokio::spawn(async move {
        use tokio::io::AsyncReadExt as _;
        const MAX_CAPTURE: usize = 4096;
        let mut buf = Vec::with_capacity(512);
        let mut chunk = [0u8; 512];
        while let Ok(n) = stderr.read(&mut chunk).await {
            if n == 0 {
                break;
            }
            if buf.len() < MAX_CAPTURE {
                let take = (MAX_CAPTURE - buf.len()).min(n);
                buf.extend_from_slice(&chunk[..take]);
            }
        }
        String::from_utf8_lossy(&buf)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .rev()
            .take(3)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(" | ")
            .chars()
            .filter(|c| !c.is_control())
            .take(320)
            .collect()
    })
}

async fn collect_bounded_stderr(task: Option<tokio::task::JoinHandle<String>>) -> String {
    let Some(handle) = task else {
        return String::new();
    };
    tokio::time::timeout(StdDuration::from_millis(500), handle)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
}

/// Boots a disposable NIC-less Linux guest with a tiny in-memory probe to prove virtualization,
/// pinned kernel/initrd, guest init, and vsock handshake work end-to-end.
pub async fn run_execution_guest_selftest(data_dir: &Path) -> Result<CheckReceipt, String> {
    if cfg!(any(test, feature = "fixture-pilot")) {
        return Err(
            "Isolated Linux guest execution is disabled in fixture-pilot / test builds.".into(),
        );
    }
    if let Some(reason) = host_isolated_check_availability(data_dir).unavailable_message() {
        return Err(reason);
    }
    let launcher = ResolvedHostLauncher::resolve(data_dir)?;
    let dir = data_dir.to_path_buf();
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let image = tokio::task::spawn_blocking(move || {
        PreparedGuestImage::prepare(&dir, CheckRecipe::Words, &cancel_flag)
    })
    .await
    .map_err(|_| "Could not prepare isolated Linux guest image.".to_owned())??;
    let job = GuestJob::from_files(
        vec!["wc".into(), "-l".into(), "probe.txt".into()],
        vec![make_job_file("probe.txt".into(), "cloak-probe\n".into())],
    )?;
    let (_cancel_tx, cancel_rx) = smol::channel::bounded(1);
    let receipt = launcher
        .run_job(&image, job, "the MicroVM probe", &cancel_rx, &|_| {})
        .await?
        .ok_or_else(|| "Isolated Linux MicroVM probe was cancelled.".to_owned())?;
    if !receipt.passed() {
        return Err(format!(
            "Isolated Linux MicroVM probe exited with code {}.",
            receipt.exit_code
        ));
    }
    Ok(receipt)
}

async fn finish_guest_child(
    child: &mut Child,
    result: Result<Option<CheckReceipt>, String>,
) -> Result<Option<CheckReceipt>, String> {
    if let Ok(Some(receipt)) = &result {
        if matches!(
            tokio::time::timeout(StdDuration::from_secs(2), child.wait()).await,
            Ok(Ok(s)) if s.success()
        ) {
            return result;
        }
        confirm_guest_exit(child).await?;
        return Err(format!(
            "The check reported exit code {}, but the isolated host did not close cleanly.",
            receipt.exit_code
        ));
    }
    confirm_guest_exit(child).await?;
    result
}

async fn confirm_guest_exit(child: &mut Child) -> Result<(), String> {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return Ok(());
    }
    let _ = child.start_kill();
    match tokio::time::timeout(StdDuration::from_secs(2), child.wait()).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => Err(format!(
            "Could not confirm the isolated check host exited: {e}"
        )),
        Err(_) => Err("Timed out waiting for the isolated check host to exit.".into()),
    }
}

pub(super) struct GuestExchangeCtx<'a> {
    pub image_digest: &'a str,
    pub stage_label: &'a str,
    pub on_step: &'a (dyn Fn(String) + Send + Sync),
    pub shutdown_after_send: bool,
}

pub(super) async fn exchange_child_stdio(
    child: &mut Child,
    job: GuestJob,
    image_digest: &str,
    stage_label: &str,
    on_step: &(dyn Fn(String) + Send + Sync),
) -> Result<CheckReceipt, String> {
    let mut output = child.stdout.take().ok_or("No guest stdout connection.")?;
    let mut input = child.stdin.take().ok_or("No guest stdin connection.")?;
    let ctx = GuestExchangeCtx {
        image_digest,
        stage_label,
        on_step,
        shutdown_after_send: true,
    };
    let receipt = exchange_guest_frames(&mut output, &mut input, job, &ctx).await?;
    drop((input, output));
    on_step("Closing isolated Linux".into());
    Ok(receipt)
}

async fn send_guest_frame<W: AsyncWrite + Unpin>(
    input: &mut W,
    bytes: &[u8],
    shutdown: bool,
) -> std::io::Result<()> {
    input.write_u32(bytes.len() as u32).await?;
    input.write_all(bytes).await?;
    input.flush().await?;
    if shutdown {
        input.shutdown().await?;
    }
    Ok(())
}

pub(super) async fn exchange_guest_frames<R, W>(
    output: &mut R,
    input: &mut W,
    job: GuestJob,
    ctx: &GuestExchangeCtx<'_>,
) -> Result<CheckReceipt, String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let ready = read_guest_packet(output).await.map_err(
        |_| "Could not start isolated Linux. Check virtualization support and installed runtime.",
    )?;
    if ready.kind != "ready" {
        return Err("The Linux helper could not open the private connection.".into());
    }
    (ctx.on_step)("Isolated Linux is ready".into());
    let bytes =
        serde_json::to_vec(&job).map_err(|e| format!("Could not encode guest request: {e}"))?;
    if bytes.len() > GUEST_REQUEST_MAX_BYTES {
        return Err("This selection is too large. Select fewer files for this check.".into());
    }
    send_guest_frame(input, &bytes, ctx.shutdown_after_send)
        .await
        .map_err(|e| format!("Could not send guest snapshot: {e}"))?;
    (ctx.on_step)("Sent files to isolated Linux".into());

    let mut start = Instant::now();
    for expected_kind in ["running", "exit"] {
        let reply = read_guest_packet(output)
            .await
            .map_err(|_| "Isolated Linux closed before reporting the result.")?;
        if reply.kind != expected_kind || reply.run != job.run || reply.snapshot != job.snapshot {
            return Err(
                "Isolated Linux could not confirm this selection. No result was recorded.".into(),
            );
        }
        if expected_kind == "running" {
            start = Instant::now();
            (ctx.on_step)(if ctx.stage_label == "the notebook" {
                "Running notebook in isolated Linux".into()
            } else {
                format!("Checking {} in isolated Linux", ctx.stage_label)
            });
        } else {
            return Ok(CheckReceipt {
                image_sha256: ctx.image_digest.to_owned(),
                snapshot_sha256: job.snapshot,
                exit_code: reply.code,
                timed_out: reply.timeout,
                elapsed_ms: start.elapsed().as_millis() as u64,
                truncated: reply.truncated,
                output: reply
                    .output
                    .chars()
                    .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
                    .take(EXECUTION_GUEST_MAX_OUTPUT_BYTES)
                    .collect(),
            });
        }
    }
    Err("Unexpected guest protocol termination.".into())
}

#[derive(Deserialize)]
struct GuestPacket {
    version: u8,
    kind: String,
    run: String,
    snapshot: String,
    code: i32,
    timeout: bool,
    truncated: bool,
    output: String,
}

async fn read_guest_packet<R: AsyncRead + Unpin>(pipe: &mut R) -> Result<GuestPacket, String> {
    let n = pipe
        .read_u32()
        .await
        .map_err(|e| format!("Guest pipe closed: {e}"))? as usize;
    if n == 0 || n > GUEST_PACKET_MAX_BYTES {
        return Err("Guest report exceeded frame size limit.".into());
    }
    let mut data = vec![0u8; n];
    pipe.read_exact(&mut data)
        .await
        .map_err(|e| format!("Incomplete guest frame: {e}"))?;
    let reply: GuestPacket =
        serde_json::from_slice(&data).map_err(|e| format!("Invalid guest frame JSON: {e}"))?;
    if reply.version != 1 {
        return Err("The installed Linux helper protocol version does not match.".into());
    }
    Ok(reply)
}

fn has_guest_pack_pair(dir: &Path, kernel_name: &str, initrd_name: &str) -> bool {
    [kernel_name, initrd_name]
        .into_iter()
        .all(|name| crate::domains::host_fs_ops::is_regular_non_symlink(&dir.join(name)))
}

fn locate_guest_pack_dir_for(
    data_dir: &Path,
    kernel_name: &str,
    initrd_name: &str,
) -> Option<PathBuf> {
    let env_dir = std::env::var("CLOAK_GUEST_PACK_DIR")
        .ok()
        .map(|d| d.trim().to_owned())
        .filter(|d| !d.is_empty())
        .map(PathBuf::from);
    let active = data_dir.join("runtimes/guest");
    let shared = platform_app_data_dir().into_iter().flat_map(|app| {
        [
            "Regents Cloak/runtimes/guest",
            "Regents/Cloak/runtimes/guest",
            "regents-cloak/runtimes/guest",
        ]
        .into_iter()
        .map(move |sub| app.join(sub))
    });
    env_dir
        .into_iter()
        .chain(std::iter::once(active.clone()))
        .chain(shared.filter(move |dir| dir != &active))
        .find(|dir| has_guest_pack_pair(dir, kernel_name, initrd_name))
}

pub fn locate_guest_pack_dir(data_dir: &Path) -> Option<PathBuf> {
    let primary = default_kernel_file_name(std::env::consts::OS, std::env::consts::ARCH);
    locate_guest_pack_dir_for(data_dir, primary, "initrd.gz").or_else(|| {
        (primary != "Image")
            .then(|| locate_guest_pack_dir_for(data_dir, "Image", "initrd.gz"))
            .flatten()
    })
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn verify_macos_bundled_helper(path: &Path, label: &str) -> Result<(), String> {
    storage::reject_symlink_path(path).map_err(|e| format!("{label} rejected: {e}"))?;
    let exe = std::env::current_exe().ok();
    match cloak_core::sidecar_integrity::locate_bundled_manifest(exe.as_deref()) {
        Some(m) => {
            let clean = manifest::resolve_non_symlink_path(&m)
                .map_err(|e| format!("{label} manifest rejected: {e}"))?;
            manifest::verify_helper_binary_strict(path, &clean, label)
        }
        None if !cfg!(debug_assertions) => {
            Err(format!("{label} cannot launch without a bundled manifest."))
        }
        None => cloak_core::verify_sidecar_before_spawn(path)
            .map_err(|e| format!("{label} integrity check failed: {e}")),
    }
}

pub fn locate_helper_binary(name: &str) -> Option<PathBuf> {
    let is_regular = |p: &Path| {
        manifest::resolve_non_symlink_path(p).ok().filter(|r| {
            std::fs::symlink_metadata(r)
                .is_ok_and(|m| !m.file_type().is_symlink() && m.file_type().is_file())
        })
    };
    let exe = std::env::current_exe().ok()?;
    let bundled = is_regular(&exe.with_file_name(name)).or_else(|| {
        let contents = exe.parent()?.parent()?;
        ["Helpers", "Resources"]
            .into_iter()
            .find_map(|sub| is_regular(&contents.join(sub).join(name)))
    });
    if bundled.is_some() {
        return bundled;
    }
    #[cfg(debug_assertions)]
    {
        if let Some(mut dir) = exe.parent().map(Path::to_path_buf) {
            for _ in 0..6 {
                for rel in [
                    "desktop/helpers/macos-check-host/build",
                    "helpers/macos-check-host/build",
                    "check-host-out",
                ] {
                    if let Some(found) = is_regular(&dir.join(rel).join(name)) {
                        return Some(found);
                    }
                }
                if !dir.pop() {
                    break;
                }
            }
        }
    }
    None
}

fn platform_app_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    return std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"));
    #[cfg(target_os = "linux")]
    return std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    #[cfg(target_os = "windows")]
    return std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from);
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionGuestStatus {
    pub backend: ExecutionBackendDescriptor,
    pub all_backends_count: usize,
    pub pack: ExecutionPackManifest,
    pub active_session_id: Option<String>,
    pub active_candidate_digest: Option<String>,
    pub active_operation_id: Option<String>,
    pub last_protocol_frames: Vec<String>,
    pub reserved_ram_mib: u64,
    pub sealed_vm_boot_floor_mib: u64,
    pub sealed_vm_idle_floor_mib: u64,
    pub windows_min_dynamic_mib: u64,
    pub destroyed_sessions_count: u64,
    pub host_shell_fallback_ever_used: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuestLaunchOutcome {
    Started {
        session_id: String,
        manifest_sha256: String,
    },
    Unavailable {
        host_os: String,
        reason: String,
        setup_link: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbePrereqKind {
    None,
    FixtureSkipped,
    UnsupportedArch,
    KvmMissing,
    KvmPermissionDenied,
    KvmSymlinkOrError,
    HcsUnsupportedOs,
    HcsUnavailable,
    ManifestMissingOrUnpinned,
    PackNotPublished,
    HostHelperMissing,
    HostHelperUnverified,
    ServiceMissing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GuestRuntimeProbe {
    pub has_pack: bool,
    pub has_host: bool,
    pub has_service: bool,
    pub has_published_pack: bool,
    pub prereq: ProbePrereqKind,
}

impl GuestRuntimeProbe {
    pub(crate) fn probe(data_dir: &Path) -> Self {
        ResolvedHostLauncher::probe(data_dir)
    }

    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    fn unavailable(prereq: ProbePrereqKind) -> Self {
        Self {
            has_pack: false,
            has_host: false,
            has_service: false,
            has_published_pack: false,
            prereq,
        }
    }

    pub(crate) fn availability(self) -> HostIsolatedCheckAvailability {
        classify_availability(
            std::env::consts::OS,
            std::env::consts::ARCH,
            self.has_pack,
            self.has_host,
            self.has_service,
            self.has_published_pack,
            self.prereq,
        )
    }

    pub(crate) fn setup_link(self) -> String {
        if matches!(
            self.availability(),
            HostIsolatedCheckAvailability::SupportedNeedsPack
        ) {
            "cloak://local/offline".into()
        } else {
            String::new()
        }
    }
}

pub fn classify_availability(
    os: &str,
    arch: &str,
    has_pack: bool,
    has_host: bool,
    has_service: bool,
    has_published_pack: bool,
    prereq: ProbePrereqKind,
) -> HostIsolatedCheckAvailability {
    use HostIsolatedCheckAvailability::*;
    use ProbePrereqKind::*;

    if prereq == FixtureSkipped {
        return SupportedNeedsHostPrereq(
            "Host virtualization probe is skipped in fixture-pilot / test mode.".into(),
        );
    }
    let norm_arch = normalize_arch(arch);
    if os.eq_ignore_ascii_case("macos") {
        if norm_arch != "aarch64" || prereq == UnsupportedArch {
            return UnsupportedHost(
                "Isolated Linux checks on macOS require Apple Silicon (arm64) with Virtualization support."
                    .into(),
            );
        }
        return match (has_pack, has_host && has_service) {
            (true, true) => SupportedReady,
            (false, true) => SupportedNeedsPack,
            (true, false) => SupportedNeedsHostPrereq(
                "The Linux guest pack is installed, but the signed check helpers \
                 (cloak-check-host / cloak-check-linux-arm64) are missing from this build."
                    .into(),
            ),
            (false, false) => SupportedNeedsHostPrereq(
                "The signed check helpers (cloak-check-host / cloak-check-linux-arm64) and \
                 execution-only Linux guest pack are missing from this build."
                    .into(),
            ),
        };
    }
    let linux = os.eq_ignore_ascii_case("linux");
    let os_title = match (linux, os.eq_ignore_ascii_case("windows")) {
        (true, _) if matches!(norm_arch, "x86_64" | "aarch64") && prereq != UnsupportedArch => {
            "Linux"
        }
        (true, _) => {
            return UnsupportedHost(format!(
                "Linux KVM/Firecracker isolated checks require x86_64 or aarch64 (detected {arch})."
            ));
        }
        (_, true) if norm_arch == "x86_64" && prereq != UnsupportedArch => "Windows",
        (_, true) => {
            return UnsupportedHost(format!(
                "Windows 11 Hyper-V HCS isolated checks require x64 (detected {arch})."
            ));
        }
        _ => {
            return UnsupportedHost(format!(
                "No isolated Linux guest backend is available for {os}/{arch}."
            ));
        }
    };
    let unpublished = || unpublished_pack(linux, arch);
    let needs_host = |mut reason: String| {
        if !has_pack && !has_published_pack {
            reason.push_str(&format!(
                " Note: no pinned {os_title} {arch} guest pack is published yet."
            ));
        }
        SupportedNeedsHostPrereq(reason)
    };
    if let Some(msg) = match prereq {
        KvmMissing if linux => Some(
            "/dev/kvm not found — enable hardware virtualization (VT-x/AMD-V) and load the kvm module.",
        ),
        KvmPermissionDenied if linux => Some(
            "/dev/kvm permission denied — add user to kvm group (`sudo usermod -aG kvm \"$USER\"` and sign out/in).",
        ),
        KvmSymlinkOrError if linux => Some(
            "/dev/kvm could not be verified as an accessible character device (symlinks are refused).",
        ),
        HcsUnsupportedOs if !linux => {
            Some("Windows 11 x64 (or Windows 10 build 19041+) with Hyper-V HCS is required.")
        }
        HcsUnavailable if !linux => Some(
            "Windows Hyper-V HCS (computecore.dll) is unavailable — enable Virtual Machine \
             Platform or Hyper-V in Windows Features and restart (WSL2 is untouched).",
        ),
        HostHelperUnverified if linux => {
            Some("firecracker binary failed manifest SHA-256 verification.")
        }
        HostHelperUnverified => {
            Some("cloak-check-host.exe failed manifest SHA-256 or Authenticode verification.")
        }
        _ => Option::None,
    } {
        return needs_host(msg.into());
    }
    match prereq {
        ManifestMissingOrUnpinned => {
            let extra = match (has_host, linux) {
                (true, _) => "",
                (false, true) => "; firecracker binary not staged",
                (false, false) => "; cloak-check-host.exe helper not staged",
            };
            PackNotPublishedYet(format!(
                "{} (missing pinned manifest entries{extra}).",
                unpublished()
            ))
        }
        PackNotPublished => PackNotPublishedYet(format!("{}.", unpublished())),
        _ if prereq == HostHelperMissing || (!has_host && prereq != ServiceMissing) => {
            needs_host(missing_host_helper(linux))
        }
        _ if prereq == ServiceMissing || !has_service => {
            let svc = expected_service_binary_name(norm_arch).unwrap_or("cloak-check-linux-amd64");
            needs_host(format!(
                "Linux guest check service ({svc}) not staged in this build."
            ))
        }
        _ if has_pack => SupportedReady,
        _ if has_published_pack => SupportedNeedsPack,
        _ => PackNotPublishedYet(format!("{}.", unpublished())),
    }
}

struct ActiveGuestSession {
    id: String,
    thread_id: String,
    candidate_digest: String,
    operation_id: String,
}

pub(crate) struct ExecutionGuestController {
    backend: &'static ExecutionBackendDescriptor,
    pack: ExecutionPackManifest,
    active: Option<ActiveGuestSession>,
    last_frames: Vec<String>,
    destroyed_sessions_count: u64,
}

impl ExecutionGuestController {
    pub(crate) fn new() -> Self {
        let backend = ExecutionBackendDescriptor::current();
        let arch = std::env::consts::ARCH;
        Self {
            backend,
            pack: ExecutionPackManifest {
                pack_id: format!("cloak-exec-guest-{}-{arch}", backend.host_os),
                target_os: backend.host_os.to_owned(),
                target_arch: arch.to_owned(),
                protocol_version: EXECUTION_GUEST_PROTOCOL_VERSION,
                signature_verified: false,
                installed: false,
                offline_import_supported: true,
            },
            active: None,
            last_frames: Vec::new(),
            destroyed_sessions_count: 0,
        }
    }

    pub(crate) fn backend(&self) -> &'static ExecutionBackendDescriptor {
        self.backend
    }

    pub(crate) fn apply_probe(&mut self, probe: GuestRuntimeProbe) -> Result<(), String> {
        self.pack.signature_verified = false;
        let availability = probe.availability();
        self.pack.installed = availability.is_ready();
        if let Some(reason) = availability.unavailable_message() {
            return Err(format!(
                "{reason} No Linux check ran — original files remain untouched. \
                 Reading, diff review, applying changes, and undo remain available."
            ));
        }
        Ok(())
    }

    pub(crate) fn refresh_runtime_availability(&mut self, data_dir: &Path) -> Result<(), String> {
        self.apply_probe(GuestRuntimeProbe::probe(data_dir))
    }

    pub(crate) fn mark_selftest_verified(&mut self) {
        self.pack.installed = true;
        self.pack.signature_verified = true;
        self.record_frame_tag("selftest ready");
        self.destroyed_sessions_count = self.destroyed_sessions_count.saturating_add(1);
    }

    pub(crate) fn status(&self) -> ExecutionGuestStatus {
        let a = self.active.as_ref();
        ExecutionGuestStatus {
            backend: self.backend.clone(),
            all_backends_count: ExecutionBackendDescriptor::ALL.len(),
            pack: self.pack.clone(),
            active_session_id: a.map(|s| s.id.clone()),
            active_candidate_digest: a.map(|s| s.candidate_digest.clone()),
            active_operation_id: a.map(|s| s.operation_id.clone()),
            last_protocol_frames: self.last_frames.clone(),
            reserved_ram_mib: a.map_or(0, |_| EXECUTION_GUEST_RAM_MIB),
            sealed_vm_boot_floor_mib: SEALED_VM_BOOT_FLOOR_MIB,
            sealed_vm_idle_floor_mib: SEALED_VM_IDLE_FLOOR_MIB,
            windows_min_dynamic_mib: WINDOWS_MIN_DYNAMIC_MIB,
            destroyed_sessions_count: self.destroyed_sessions_count,
            host_shell_fallback_ever_used: false,
        }
    }

    fn validate_guest_rel_path(rel: &str) -> Result<(), String> {
        let p = Path::new(rel);
        if rel.trim().is_empty() || p.is_absolute() || rel.chars().any(char::is_control) {
            return Err("Guest path must be non-empty, printable, and relative.".into());
        }
        for comp in p.components() {
            match comp {
                Component::Normal(seg) => {
                    let low = seg.to_string_lossy().to_ascii_lowercase();
                    if matches!(low.as_str(), ".env" | "id_rsa" | "id_ed25519" | ".git")
                        || low.starts_with(".env.")
                        || low.ends_with(".pem")
                        || low.ends_with(".key")
                    {
                        return Err(format!("Secret path '{rel}' excluded from guest staging."));
                    }
                }
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(format!("Path escape '{rel}' rejected in guest staging."));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn stage_and_launch(
        &mut self,
        probe: GuestRuntimeProbe,
        thread_id: &str,
        candidate_digest: &str,
        operation_id: &str,
        staged_files: &BTreeMap<String, String>,
    ) -> Result<GuestLaunchOutcome, String> {
        let (mut total_bytes, mut hasher) = (0usize, Sha256::new());
        for (rel, body) in staged_files {
            Self::validate_guest_rel_path(rel)?;
            total_bytes = total_bytes.saturating_add(body.len());
            if total_bytes > EXECUTION_GUEST_MAX_STAGE_BYTES {
                return Err("Staged payload exceeds 32 MiB guest quota.".into());
            }
            hasher.update(rel.as_bytes());
            hasher.update(b"\0");
            hasher.update(body.as_bytes());
        }
        if let Err(reason) = self.apply_probe(probe) {
            return Ok(GuestLaunchOutcome::Unavailable {
                host_os: self.backend.host_os.to_owned(),
                reason,
                setup_link: probe.setup_link(),
            });
        }
        self.destroy_active_session("swept_before_reuse");
        let session_id = format!("exec-{}", &Uuid::new_v4().simple().to_string()[..10]);
        self.active = Some(ActiveGuestSession {
            id: session_id.clone(),
            thread_id: thread_id.to_owned(),
            candidate_digest: candidate_digest.to_owned(),
            operation_id: operation_id.to_owned(),
        });
        self.last_frames.clear();
        Ok(GuestLaunchOutcome::Started {
            session_id,
            manifest_sha256: hex::encode(hasher.finalize()),
        })
    }

    pub(crate) fn finish_async_run(&mut self, session_id: &str, outcome: &CheckOutcome) {
        if !self.active.as_ref().is_some_and(|p| p.id == session_id) {
            return;
        }
        match outcome {
            CheckOutcome::Complete(_) => {
                self.pack.signature_verified = true;
                self.record_frame_tag("exit (receipt recorded)");
                self.destroy_active_session("completed");
            }
            CheckOutcome::Stopped => self.destroy_active_session("stopped"),
            CheckOutcome::Unavailable(_) => {
                self.pack.signature_verified = false;
                self.destroy_active_session("unavailable");
            }
        }
    }

    pub(crate) fn destroy_session_for_thread(&mut self, thread_id: &str, reason: &str) {
        if self
            .active
            .as_ref()
            .is_some_and(|s| s.thread_id == thread_id)
        {
            self.destroy_active_session(reason);
        }
    }

    fn destroy_active_session(&mut self, reason: &str) {
        if self.active.take().is_some() {
            if reason != "completed" {
                self.record_frame_tag("cancel");
            }
            self.record_frame_tag("session closed");
            self.destroyed_sessions_count = self.destroyed_sessions_count.saturating_add(1);
        }
    }

    pub(crate) fn record_frame_tag(&mut self, tag: &str) {
        self.last_frames.push(tag.to_owned());
        if self.last_frames.len() > 16 {
            self.last_frames.remove(0);
        }
    }
}

pub fn build_workspace_approval_binding(
    operation_kind: &str,
    destination: &str,
    artifact_sha256_hex: &str,
    max_cost_micro_usd: u64,
    policy: &PolicySnapshot,
) -> ApprovalBindingV3 {
    let artifact_or_args_sha256 = if artifact_sha256_hex.starts_with("sha256:") {
        artifact_sha256_hex.to_owned()
    } else {
        format!("sha256:{artifact_sha256_hex}")
    };
    ApprovalBindingV3 {
        schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
        approval_id: Uuid::new_v4(),
        operation_kind: operation_kind.to_owned(),
        stage: ApprovalStage::from_op_id(operation_kind),
        destination: destination.to_owned(),
        artifact_or_args_sha256,
        max_cost_micro_usd,
        currency: "USD".into(),
        expires_at_rfc3339: (Utc::now() + Duration::minutes(10)).to_rfc3339(),
        policy_epoch: policy.policy_epoch,
        posture_hash: policy.posture_hash.clone(),
        challenge_nonce: Uuid::new_v4().simple().to_string(),
        approving_principal_id: Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0001),
        approving_device_id: format!("cloak-desktop-{}", std::env::consts::OS),
    }
}
