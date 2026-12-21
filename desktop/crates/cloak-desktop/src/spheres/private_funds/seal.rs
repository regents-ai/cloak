//! Cross-platform GPUI SEAL Sepolia Private Rail (`Polylog-Labs/seal-mono-repo`).
//!
//! Zero Swift, zero `cfg!(windows)`/`#[cfg(target_os)]` UI branches, zero env vars required:
//! - Auto-discovers verified `anon_funds_seal` on-demand pack or persisted user-pinned binary.
//! - Dedicated cross-platform Sepolia signer sealed in `SecretStore` behind OS Owner Presence.
//! - Runs confined `seal-cli` via `cloak_core::seal_exec::execute_confined` (macOS Seatbelt,
//!   Linux `bubblewrap` + Landlock v4+, Windows Job Object) with 750 MiB `MemoryGovernor` lease.
//! - Offline-capable `0600` encrypted backup export/verify, generation-fenced async tasks,
//!   live worker cancellation, and unconditional teardown on lock, rail switch, or Tor loss.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cloak_core::app_platform::OwnerOnlyJournal;
use cloak_core::models::detect_system_memory_gib;
use cloak_core::seal::{
    BACKUP_WARNING, PROVER_MIN_HEADROOM_BYTES, SEAL_MAINNET_AUDITED, SECURITY_DISCLOSURE,
    SEPOLIA_CHAIN_ID, SEPOLIA_DEFAULT_RPC_URL, SEPOLIA_POOL, SEPOLIA_RFQ_ADAPTER, SealAction,
    SealAddressSummary, SealBackupReceipt, SealBalanceRow, SealBalanceSnapshot, SealPositionSpec,
    registry_snapshot_with_reserved, validate_seal_address,
};
use cloak_core::seal_exec::{
    SealExecuteRequest, SealExecuteResult, SealSignerStatus, SealVerifiedBinary,
    cancel_active_executions, cancel_work_dir_executions, execute_confined, load_seal_signer_key,
    prepare_owner_only_dir, provision_seal_signer, seal_confinement_summary, seal_signer_status,
    verify_backup_file, verify_pinned_binary,
};
use cloak_core::sidecar_integrity::{
    env_override_binary, locate_bundled_manifest, verify_sidecar_against_manifest,
};
use cloak_core::trust_bundle::sha256_file_hex;
use cloak_desktop_service::DesktopService;
use cloak_desktop_service::domains::wallet_review::custody_bridge::probe_private_funds_tor_socks;
use cloak_desktop_service::domains::wallet_review::private_funds_policy::SealBackupGate;
use cloak_ui_kit::{
    Btn, NoticeTone, act_btn, btn, btn_pair, choice_strip, col, format_bytes, kv_sub,
    middle_truncate, pick, selectable_row, v_btn, window_mount_hook, wrap_bar,
};
use gpui_kit::component::h_flex;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wallet_clear_sign_core::{U256, format_exact_decimal};

use crate::runtime_packs::{PackPolicy, RuntimePacksGlobal, find_spec, pack_action_view};
use crate::spheres::shared_integration::{readout_row, wipe_opt_secret, wipe_secret_string};
use crate::workspace::WorkspaceWindow;

use super::models::mask_if_shielded;
use super::rail_panels::{RailPanel, funds_session_open, rail_stack};
use super::shell::{choice_bar, input_strip, pf_row};
use super::state::{
    PrivateFundsUiRegistry, copy_owned_secret_to_clipboard, ensure_window_eviction,
    parse_nonzero_evm_addr, parse_positive_decimal_units, update_window_state, with_window_state,
};

const QUOTE_TTL: Duration = Duration::from_secs(120);
const SEAL_PACK_ID: &str = "anon_funds_seal";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum SealTab {
    #[default]
    Overview,
    DepositEarn,
    SendSwap,
    Backup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SealBinarySource {
    RuntimePack,
    LocalPin,
    DevEnv,
}

impl SealBinarySource {
    const fn label(self) -> &'static str {
        match self {
            Self::RuntimePack => "Signed anon_funds_seal pack",
            Self::LocalPin => "Pinned local seal binary",
            Self::DevEnv => "Dev CLOAK_SEAL_BIN override",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase", default)]
struct SealDeploymentBackup {
    path: String,
    sha256_hex: String,
    mode_octal: String,
    verified_by_binary_sha256: String,
    verified_at_unix: u64,
    stale_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase", default)]
struct SealRailDiskState {
    schema_version: u32,
    binary_path: Option<String>,
    binary_sha256: Option<String>,
    backups_by_deployment: BTreeMap<String, SealDeploymentBackup>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SealQuoteKind {
    Deposit,
    Convert,
    Withdraw,
}

#[derive(Debug, Clone)]
struct SealBoundQuote {
    kind: SealQuoteKind,
    position_id: String,
    dest_position_id: Option<String>,
    amount_atomic: String,
    recipient_lower: Option<String>,
    quoted_out_atomic: String,
    min_out_atomic: String,
    out_decimals: u8,
    out_symbol: String,
    created_at: Instant,
}

impl SealBoundQuote {
    fn is_fresh(
        &self,
        kind: SealQuoteKind,
        pos_id: &str,
        dest_id: Option<&str>,
        amount_atomic: &str,
        recip_lower: Option<&str>,
    ) -> bool {
        self.kind == kind
            && self.position_id.eq_ignore_ascii_case(pos_id)
            && self.dest_position_id.as_deref() == dest_id
            && self.amount_atomic == amount_atomic
            && self.recipient_lower.as_deref() == recip_lower
            && self.created_at.elapsed() < QUOTE_TTL
    }
}

#[derive(Clone)]
struct SealInputs {
    amount: Entity<InputState>,
    recipient: Entity<InputState>,
    pin_sha: Entity<InputState>,
    words_in: Entity<InputState>,
}

#[derive(Clone, Default)]
pub(super) struct SealUiState {
    tab: SealTab,
    selected_pos_idx: usize,
    convert_pair_idx: usize,
    send_direct_final: bool,
    disk_load_started: bool,
    disk: SealRailDiskState,
    resolved_binary: Option<(SealVerifiedBinary, SealBinarySource)>,
    binary_note: Option<String>,
    signer: Option<SealSignerStatus>,
    balances: Option<SealBalanceSnapshot>,
    own_seal_address: Option<String>,
    one_time_recovery_words: Option<String>,
    quote: Option<SealBoundQuote>,
    last_dry_run_summary: Option<String>,
    last_payment_file: Option<String>,
    last_rfq_precommitment: Option<String>,
    recipient_validation: Option<Result<SealAddressSummary, String>>,
    amount_draft: String,
    recipient_draft: String,
    pin_sha_draft: String,
    words_draft: String,
    inputs: Option<SealInputs>,
    pending_sync_inputs: bool,
    active_job: Option<(u64, &'static str)>,
    active_is_network: bool,
}

impl Drop for SealUiState {
    fn drop(&mut self) {
        self.clear_secrets();
    }
}

impl SealUiState {
    pub(super) fn clear_secrets(&mut self) {
        wipe_opt_secret(&mut self.one_time_recovery_words);
        wipe_secret_string(&mut self.words_draft);
    }

    pub(super) fn cancel_in_flight(&mut self) {
        self.active_job = None;
        self.active_is_network = false;
    }

    pub(super) fn cancel_network_only(&mut self) {
        let _ = cancel_active_executions(true);
        self.quote = None;
        self.last_dry_run_summary = None;
        if self.active_is_network {
            self.active_job = None;
            self.active_is_network = false;
        }
    }

    pub(super) fn teardown(&mut self, hard: bool) {
        let _ = cancel_active_executions(!hard);
        self.cancel_in_flight();
        self.clear_secrets();
        self.quote = None;
        self.last_dry_run_summary = None;
        self.last_rfq_precommitment = None;
        self.last_payment_file = None;
        if hard {
            self.disk_load_started = false;
            self.balances = None;
            self.own_seal_address = None;
            self.signer = None;
            self.resolved_binary = None;
            self.binary_note = None;
            self.recipient_validation = None;
            self.amount_draft.clear();
            self.recipient_draft.clear();
            self.pending_sync_inputs = true;
        } else {
            self.pending_sync_inputs = true;
        }
    }

    fn invalidate_staged(&mut self) {
        self.quote = None;
        self.last_dry_run_summary = None;
    }

    fn create_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        wid: String,
        weak_win: WeakEntity<WorkspaceWindow>,
    ) -> Vec<Subscription> {
        let mut mk = |ph: &'static str, val: &str, limit, masked| {
            cx.new(|cx| {
                let mut st = cloak_ui_kit::capped_input(window, cx, ph, limit).masked(masked);
                if !val.is_empty() {
                    st.set_value(val.to_owned(), window, cx);
                }
                st
            })
        };
        let inputs = SealInputs {
            amount: mk(
                "Exact amount (e.g. 0.05 or 25.00)…",
                &self.amount_draft,
                48,
                false,
            ),
            recipient: mk(
                "SEAL_… (1,758 letters) or 0x… Sepolia address…",
                &self.recipient_draft,
                1_820,
                false,
            ),
            pin_sha: mk(
                "64-hex SHA-256 pin for local seal binary…",
                &self.pin_sha_draft,
                80,
                false,
            ),
            words_in: mk(
                "24 recovery words (for restore only — wiped on lock)…",
                &self.words_draft,
                512,
                true,
            ),
        };
        let mut sub = |ent: &Entity<InputState>, f: fn(&mut SealUiState, String)| {
            let (w, weak) = (wid.clone(), weak_win.clone());
            cx.subscribe(ent, move |st, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let v = st.read(cx).value().to_string();
                    update_window_state(cx, &w, |s| f(&mut s.seal, v));
                    let _ = weak.update(cx, |_, cx| cx.notify());
                }
            })
        };
        let subs = vec![
            sub(&inputs.amount, |sl, v| {
                if sl.amount_draft != v {
                    sl.amount_draft = v;
                    sl.invalidate_staged();
                }
            }),
            sub(&inputs.recipient, |sl, v| {
                if sl.recipient_draft != v {
                    let trimmed = v.trim();
                    sl.recipient_validation = (trimmed.starts_with("SEAL_") || trimmed.len() > 64)
                        .then(|| validate_seal_address(trimmed).map_err(|e| e.message));
                    sl.recipient_draft = v;
                    sl.invalidate_staged();
                }
            }),
            sub(&inputs.pin_sha, |sl, v| sl.pin_sha_draft = v),
            sub(&inputs.words_in, |sl, mut v| {
                wipe_secret_string(&mut sl.words_draft);
                sl.words_draft = v.chars().take(512).collect();
                wipe_secret_string(&mut v);
            }),
        ];
        self.inputs = Some(inputs);
        subs
    }
}

fn seal_work_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("seal-sepolia")
}

fn seal_journal(data_dir: &Path) -> OwnerOnlyJournal<SealRailDiskState> {
    OwnerOnlyJournal::new(seal_work_dir(data_dir).join("rail-state.json"))
}

fn load_disk_state_readonly(data_dir: &Path) -> SealRailDiskState {
    seal_journal(data_dir).load_read_only().unwrap_or_default()
}

fn mutate_disk_state(
    data_dir: &Path,
    f: impl FnOnce(&mut SealRailDiskState),
) -> Result<SealRailDiskState, String> {
    let _ = prepare_owner_only_dir(&seal_work_dir(data_dir)).map_err(|e| e.message)?;
    let (updated, ()) = seal_journal(data_dir).mutate_typed(
        |st| {
            st.schema_version = 1;
            f(st);
            Ok((true, ()))
        },
        |e| format!("Refused symlink SEAL state file: {e}"),
        |e| format!("Cannot save SEAL state: {e}"),
    )?;
    Ok(updated)
}

fn deployment_id() -> String {
    registry_snapshot_with_reserved(host_ram_bytes(), 0)
        .pins
        .deployment_id
}

fn host_ram_bytes() -> u64 {
    detect_system_memory_gib()
        .unwrap_or(16)
        .saturating_mul(1_073_741_824)
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn backup_gate_for(disk: &SealRailDiskState, dep_id: &str) -> SealBackupGate {
    let Some(b) = disk.backups_by_deployment.get(dep_id) else {
        return SealBackupGate::NotExported;
    };
    if b.stale_reason.is_none()
        && let Ok(v) =
            SealBackupGate::verify_with_binary(&b.verified_by_binary_sha256, &b.sha256_hex)
    {
        return v;
    }
    if !b.path.trim().is_empty() {
        SealBackupGate::ExportedUnverified {
            backup_path: b.path.clone(),
        }
    } else {
        SealBackupGate::NotExported
    }
}

fn resolve_pinned_seal_binary(
    data_dir: &Path,
    disk: &SealRailDiskState,
) -> Result<Option<(SealVerifiedBinary, SealBinarySource)>, String> {
    let win = cloak_platform::PlatformCapabilities::current().is_windows();
    let bin_name = pick(win, "seal.exe", "seal");
    let manifest = std::env::current_exe()
        .ok()
        .and_then(|e| locate_bundled_manifest(Some(&e)));
    if let Some(ref mp) = manifest {
        for sub in ["runtime-packs/anon_funds_seal", "packs/anon_funds_seal"] {
            let cand = data_dir.join(sub).join(bin_name);
            let regular = std::fs::symlink_metadata(&cand)
                .is_ok_and(|m| !m.file_type().is_symlink() && m.is_file() && m.len() > 0);
            if regular && verify_sidecar_against_manifest(&cand, mp).is_ok() {
                let sha = sha256_file_hex(&cand)
                    .map_err(|e| format!("Could not hash {SEAL_PACK_ID} binary: {e}"))?;
                let v =
                    verify_pinned_binary(&cand.to_string_lossy(), &sha).map_err(|e| e.message)?;
                return Ok(Some((v, SealBinarySource::RuntimePack)));
            }
        }
    }
    if let (Some(p), Some(sha)) = (
        disk.binary_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        disk.binary_sha256
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    ) {
        let v = verify_pinned_binary(p, sha).map_err(|e| e.message)?;
        return Ok(Some((v, SealBinarySource::LocalPin)));
    }
    if let Some(env_bin) = env_override_binary("CLOAK_SEAL_BIN") {
        let raw_sha = std::env::var("CLOAK_SEAL_BIN_SHA256").unwrap_or_default();
        let clean = raw_sha
            .trim()
            .strip_prefix("sha256:")
            .unwrap_or(raw_sha.trim());
        if clean.is_empty() {
            return Err(
                "CLOAK_SEAL_BIN is set, but CLOAK_SEAL_BIN_SHA256 is missing a 64-hex pin.".into(),
            );
        }
        let v = verify_pinned_binary(&env_bin.to_string_lossy(), clean).map_err(|e| e.message)?;
        return Ok(Some((v, SealBinarySource::DevEnv)));
    }
    Ok(None)
}

fn format_atomic(raw: &str, decimals: u8) -> String {
    U256::from_canonical_dec_str(raw.trim()).map_or_else(
        |_| raw.to_owned(),
        |u| format_exact_decimal(u, decimals, true),
    )
}

fn pos_label(p: &SealPositionSpec) -> String {
    format!("{} {}", p.symbol, pick(p.mode == "aave", "Aave", "Cash"))
}

fn convertible_pairs(positions: &[SealPositionSpec]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (i, src) in positions.iter().enumerate() {
        if let Some(j) = positions
            .iter()
            .position(|dst| dst.token.eq_ignore_ascii_case(&src.token) && dst.mode != src.mode)
        {
            out.push((i, j));
        }
    }
    out
}

fn extract_review_str(data: &Value, key: &str) -> Option<String> {
    data.get("review")
        .and_then(|r| r.get(key))
        .or_else(|| data.get(key))
        .and_then(|v| v.as_str().map(str::to_owned))
}

fn extract_payment_address(data: &Value) -> Option<String> {
    data.get("paymentAddress")
        .or_else(|| data.get("account").and_then(|a| a.get("paymentAddress")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| s.starts_with("SEAL_"))
        .map(str::to_owned)
}

struct ProverLeaseGuard {
    svc: DesktopService,
    lease_id: u64,
}

impl Drop for ProverLeaseGuard {
    fn drop(&mut self) {
        let _ = self.svc.acknowledge_prover_quiescence(self.lease_id);
    }
}

#[derive(Clone)]
enum SealJob {
    LoadDisk,
    PickAndPinBinary {
        expected_sha: String,
    },
    ProvisionSigner,
    SyncBalances,
    AccountNew,
    AccountImportWords {
        words: String,
    },
    AccountImportBackup,
    ExportBackup,
    VerifyBackupFile,
    QuoteDeposit {
        pos: SealPositionSpec,
        amount_atomic: String,
    },
    ExecuteDeposit {
        pos: SealPositionSpec,
        amount_atomic: String,
        min_shares: String,
    },
    QuoteConvert {
        src: SealPositionSpec,
        dst: SealPositionSpec,
        shares: String,
    },
    ExecuteConvert {
        src: SealPositionSpec,
        dst: SealPositionSpec,
        shares: String,
        min_shares: String,
    },
    QuoteWithdraw {
        pos: SealPositionSpec,
        shares: String,
        recipient: Option<String>,
    },
    ExecuteWithdraw {
        pos: SealPositionSpec,
        shares: String,
        recipient: Option<String>,
        min_assets: String,
    },
    PlanConsolidate {
        pos: SealPositionSpec,
    },
    ExecuteConsolidate {
        pos: SealPositionSpec,
    },
    PlanSend {
        pos: SealPositionSpec,
        shares: String,
        recipient_seal: String,
        direct: bool,
    },
    ExecuteSend {
        pos: SealPositionSpec,
        shares: String,
        recipient_seal: String,
        direct: bool,
    },
    ImportPayment,
    ClaimPayment {
        commitment: String,
    },
    ReclaimPayment {
        commitment: String,
    },
    RfqPrecommitment {
        pos: SealPositionSpec,
    },
}

impl SealJob {
    fn label(&self) -> &'static str {
        match self {
            Self::LoadDisk => "Checking SEAL state…",
            Self::PickAndPinBinary { .. } => "Pinning local SEAL binary…",
            Self::ProvisionSigner => "Creating Sepolia signer…",
            Self::SyncBalances => "Syncing Sepolia balances…",
            Self::AccountNew => "Creating SEAL account…",
            Self::AccountImportWords { .. } => "Restoring from 24 words…",
            Self::AccountImportBackup => "Importing encrypted backup…",
            Self::ExportBackup => "Exporting 0600 backup…",
            Self::VerifyBackupFile => "Verifying backup file…",
            Self::QuoteDeposit { .. } => "Quoting Sepolia deposit…",
            Self::ExecuteDeposit { .. } => "Executing deposit…",
            Self::QuoteConvert { .. } => "Quoting Cash ↔ Aave…",
            Self::ExecuteConvert { .. } => "Proving conversion…",
            Self::QuoteWithdraw { .. } => "Quoting withdrawal…",
            Self::ExecuteWithdraw { .. } => "Proving withdrawal…",
            Self::PlanConsolidate { .. } => "Planning consolidation…",
            Self::ExecuteConsolidate { .. } => "Consolidating notes…",
            Self::PlanSend { .. } => "Checking private send…",
            Self::ExecuteSend { .. } => "Proving private payment…",
            Self::ImportPayment => "Importing payment file…",
            Self::ClaimPayment { .. } => "Claiming payment…",
            Self::ReclaimPayment { .. } => "Reclaiming payment…",
            Self::RfqPrecommitment { .. } => "Generating RFQ precommitment…",
        }
    }

    fn is_network(&self) -> bool {
        !matches!(
            self,
            Self::LoadDisk
                | Self::PickAndPinBinary { .. }
                | Self::ProvisionSigner
                | Self::ExportBackup
                | Self::VerifyBackupFile
        )
    }

    fn needs_prover_lease(&self) -> bool {
        matches!(
            self,
            Self::ExecuteDeposit { .. }
                | Self::ExecuteConvert { .. }
                | Self::ExecuteWithdraw { .. }
                | Self::ExecuteConsolidate { .. }
                | Self::ExecuteSend { .. }
                | Self::ClaimPayment { .. }
                | Self::ReclaimPayment { .. }
        )
    }

    fn presence_prompt(&self) -> Option<String> {
        match self {
            Self::ProvisionSigner => {
                Some("Create a dedicated SEAL Sepolia signer key in Cloak.".into())
            }
            Self::AccountNew => {
                Some("Create a new SEAL Sepolia account (24 recovery words).".into())
            }
            Self::AccountImportWords { .. } => {
                Some("Restore SEAL Sepolia account from 24 words.".into())
            }
            Self::AccountImportBackup => {
                Some("Import encrypted SEAL backup into your Sepolia wallet.".into())
            }
            Self::ExportBackup => Some("Export encrypted 0600 SEAL Sepolia backup file.".into()),
            Self::ExecuteDeposit { pos, .. } => Some(format!(
                "Execute public Sepolia deposit into {}.",
                pos_label(pos)
            )),
            Self::ExecuteConvert { src, dst, .. } => Some(format!(
                "Prove and execute SEAL {} → {} conversion.",
                pos_label(src),
                pos_label(dst)
            )),
            Self::ExecuteWithdraw { pos, .. } => Some(format!(
                "Prove and execute public withdrawal from {}.",
                pos_label(pos)
            )),
            Self::ExecuteConsolidate { pos } => Some(format!(
                "Prove and consolidate SEAL notes in {}.",
                pos_label(pos)
            )),
            Self::ExecuteSend { pos, direct, .. } => Some(format!(
                "Prove and send {} SEAL payment in {}.",
                pick(*direct, "final direct", "7-day reclaimable"),
                pos_label(pos)
            )),
            Self::ImportPayment => {
                Some("Import a private SEAL payment file into your Sepolia wallet.".into())
            }
            Self::ClaimPayment { .. } => {
                Some("Prove and claim incoming SEAL payment on Sepolia.".into())
            }
            Self::ReclaimPayment { .. } => {
                Some("Prove and reclaim expired SEAL payment on Sepolia.".into())
            }
            Self::RfqPrecommitment { pos } => Some(format!(
                "Generate SEAL RFQ precommitment for {}.",
                pos_label(pos)
            )),
            _ => None,
        }
    }

    fn marks_backup_stale(&self) -> bool {
        matches!(
            self,
            Self::AccountNew
                | Self::ExecuteDeposit { .. }
                | Self::ExecuteConvert { .. }
                | Self::ExecuteWithdraw { .. }
                | Self::ExecuteConsolidate { .. }
                | Self::ExecuteSend { .. }
                | Self::ImportPayment
                | Self::ClaimPayment { .. }
                | Self::ReclaimPayment { .. }
                | Self::RfqPrecommitment { .. }
        )
    }
}

#[derive(Default)]
struct SealJobOutcome {
    disk: Option<SealRailDiskState>,
    binary: Option<(SealVerifiedBinary, SealBinarySource)>,
    binary_note: Option<String>,
    signer: Option<SealSignerStatus>,
    balances: Option<SealBalanceSnapshot>,
    own_seal_address: Option<String>,
    recovery_words: Option<String>,
    quote: Option<SealBoundQuote>,
    dry_run_summary: Option<String>,
    payment_file: Option<String>,
    rfq_precommitment: Option<String>,
    status_msg: Option<String>,
    clear_words_draft: bool,
}

fn ensure_seal_inputs(window: &mut Window, cx: &mut Context<WorkspaceWindow>, window_id: &str) {
    ensure_window_eviction(window_id, window, cx);
    let weak = cx.weak_entity();
    cx.update_global::<PrivateFundsUiRegistry, ()>(|reg, cx| {
        let st = reg.0.entry_mut(window_id);
        if st.seal.inputs.is_none() {
            let subs = st
                .seal
                .create_inputs(window, cx, window_id.to_owned(), weak);
            reg.0.extend_subscriptions(window_id, subs);
        }
    });
}

fn sync_seal_inputs(window: &mut Window, cx: &mut Context<WorkspaceWindow>, window_id: &str) {
    let pairs = with_window_state(cx, window_id, |s| {
        s.seal.pending_sync_inputs = false;
        let i = s.seal.inputs.as_ref()?;
        Some(
            [
                (&i.amount, &s.seal.amount_draft),
                (&i.recipient, &s.seal.recipient_draft),
                (&i.pin_sha, &s.seal.pin_sha_draft),
                (&i.words_in, &s.seal.words_draft),
            ]
            .map(|(inp, val)| (inp.clone(), val.to_owned())),
        )
    });
    for (inp, val) in pairs.into_iter().flatten() {
        if inp.read(cx).value().as_str() != val {
            inp.update(cx, |i, cx| i.set_value(val, window, cx));
        }
    }
}

fn mark_backup_stale_on_disk(
    data_dir: &Path,
    dep_id: &str,
    reason: &str,
) -> Option<SealRailDiskState> {
    mutate_disk_state(data_dir, |st| {
        if let Some(entry) = st.backups_by_deployment.get_mut(dep_id) {
            entry.stale_reason = Some(reason.to_owned());
        }
    })
    .ok()
}

fn record_verified_backup(
    data_dir: &Path,
    dep_id: &str,
    rec: &SealBackupReceipt,
    bin_sha: &str,
) -> Result<SealRailDiskState, String> {
    mutate_disk_state(data_dir, |st| {
        st.backups_by_deployment.insert(
            dep_id.to_owned(),
            SealDeploymentBackup {
                path: rec.path.clone(),
                sha256_hex: rec.sha256_hex.clone(),
                mode_octal: rec.mode_octal.clone(),
                verified_by_binary_sha256: bin_sha.to_owned(),
                verified_at_unix: now_unix(),
                stale_reason: None,
            },
        );
    })
}

fn build_exec_outcome(
    job: &SealJob,
    res: SealExecuteResult,
    disk: Option<SealRailDiskState>,
) -> SealJobOutcome {
    let mut out = SealJobOutcome {
        disk,
        binary: None,
        binary_note: None,
        signer: None,
        balances: res.balances,
        own_seal_address: extract_payment_address(&res.data),
        recovery_words: res.recovery_words,
        quote: None,
        dry_run_summary: None,
        payment_file: res.payment_file_path,
        rfq_precommitment: None,
        status_msg: None,
        clear_words_draft: matches!(job, SealJob::AccountImportWords { .. }),
    };
    let tx = res.data.get("txHash").and_then(Value::as_str);
    match job {
        SealJob::SyncBalances => {
            out.status_msg =
                Some("Synced SEAL Sepolia balances and pending payments over Tor.".into());
        }
        SealJob::AccountNew => {
            out.status_msg = Some("Created SEAL Sepolia account. Copy your 24 recovery words now and export a 0600 backup.".into());
        }
        SealJob::AccountImportWords { .. } => {
            out.status_msg = Some(
                concat!(
                    "Restored SEAL account from 24 words. ",
                    "Import your encrypted backup to restore memos and RFQ legs.",
                )
                .into(),
            );
        }
        SealJob::AccountImportBackup => {
            let imported = res.data.get("imported").and_then(Value::as_bool);
            out.status_msg = Some(if imported == Some(false) {
                "Backup opened, but contained no records for this Sepolia deployment (imported: false).".into()
            } else {
                "Imported encrypted SEAL backup records into your Sepolia wallet.".into()
            });
        }
        SealJob::ExportBackup => {
            if let Some(rec) = res.backup_receipt {
                out.status_msg = Some(format!(
                    "Exported and verified 0600 backup ({} bytes, sha256:{}…).",
                    rec.bytes,
                    &rec.sha256_hex[..12.min(rec.sha256_hex.len())]
                ));
            }
        }
        SealJob::QuoteDeposit { pos, amount_atomic } => {
            if let (Some(q), Some(min_s)) = (
                extract_review_str(&res.data, "shares"),
                extract_review_str(&res.data, "minShares"),
            ) {
                out.status_msg = Some(format!(
                    "Deposit quote ready: {} → min {} shares (valid 120s).",
                    format_atomic(&q, pos.decimals),
                    format_atomic(&min_s, pos.decimals)
                ));
                out.quote = Some(SealBoundQuote {
                    kind: SealQuoteKind::Deposit,
                    position_id: pos.id.clone(),
                    dest_position_id: None,
                    amount_atomic: amount_atomic.clone(),
                    recipient_lower: None,
                    quoted_out_atomic: q,
                    min_out_atomic: min_s,
                    out_decimals: pos.decimals,
                    out_symbol: pos.symbol.clone(),
                    created_at: Instant::now(),
                });
            }
        }
        SealJob::QuoteConvert { src, dst, shares } => {
            if let (Some(q), Some(min_s)) = (
                extract_review_str(&res.data, "destinationShares"),
                extract_review_str(&res.data, "minShares"),
            ) {
                out.status_msg = Some(format!(
                    "Conversion quote ready: {} → min {} {} shares (valid 120s).",
                    format_atomic(&q, dst.decimals),
                    format_atomic(&min_s, dst.decimals),
                    pos_label(dst)
                ));
                out.quote = Some(SealBoundQuote {
                    kind: SealQuoteKind::Convert,
                    position_id: src.id.clone(),
                    dest_position_id: Some(dst.id.clone()),
                    amount_atomic: shares.clone(),
                    recipient_lower: None,
                    quoted_out_atomic: q,
                    min_out_atomic: min_s,
                    out_decimals: dst.decimals,
                    out_symbol: dst.symbol.clone(),
                    created_at: Instant::now(),
                });
            }
        }
        SealJob::QuoteWithdraw {
            pos,
            shares,
            recipient,
        } => {
            if let (Some(q), Some(min_a)) = (
                extract_review_str(&res.data, "assets"),
                extract_review_str(&res.data, "minAssets"),
            ) {
                out.status_msg = Some(format!(
                    "Withdrawal quote ready: {} {} (min {}, valid 120s).",
                    format_atomic(&q, pos.decimals),
                    pos.symbol,
                    format_atomic(&min_a, pos.decimals)
                ));
                out.quote = Some(SealBoundQuote {
                    kind: SealQuoteKind::Withdraw,
                    position_id: pos.id.clone(),
                    dest_position_id: None,
                    amount_atomic: shares.clone(),
                    recipient_lower: recipient.as_ref().map(|r| r.to_ascii_lowercase()),
                    quoted_out_atomic: q,
                    min_out_atomic: min_a,
                    out_decimals: pos.decimals,
                    out_symbol: pos.symbol.clone(),
                    created_at: Instant::now(),
                });
            }
        }
        SealJob::PlanConsolidate { pos } => {
            let notes = res
                .data
                .pointer("/review/notes")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let sh = extract_review_str(&res.data, "shares").unwrap_or_default();
            out.dry_run_summary = Some(format!(
                "Consolidate dry-run: {notes} notes ({} {}) ready in {}.",
                format_atomic(&sh, pos.decimals),
                pos.symbol,
                pos_label(pos)
            ));
            out.status_msg = out.dry_run_summary.clone();
        }
        SealJob::PlanSend { pos, direct, .. } => {
            let sh = extract_review_str(&res.data, "shares").unwrap_or_default();
            out.dry_run_summary = Some(format!(
                "Dry-run OK: {} {} ({}, {}). No transaction broadcast.",
                format_atomic(&sh, pos.decimals),
                pos.symbol,
                pos_label(pos),
                pick(*direct, "final direct", "7-day reclaimable")
            ));
            out.status_msg = out.dry_run_summary.clone();
        }
        SealJob::RfqPrecommitment { pos } => {
            let pre = res
                .data
                .get("precommitmentHex")
                .or_else(|| res.data.get("precommitment"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            out.rfq_precommitment = pre;
            out.status_msg = Some(format!(
                "Created RFQ receiving precommitment for {}. Export an updated 0600 backup.",
                pos_label(pos)
            ));
        }
        SealJob::ImportPayment => {
            out.status_msg = Some("Imported private SEAL payment file and synced balances.".into());
        }
        SealJob::ExecuteDeposit { .. }
        | SealJob::ExecuteConvert { .. }
        | SealJob::ExecuteWithdraw { .. }
        | SealJob::ExecuteConsolidate { .. }
        | SealJob::ExecuteSend { .. }
        | SealJob::ClaimPayment { .. }
        | SealJob::ReclaimPayment { .. } => {
            let suffix =
                tx.map_or_else(String::new, |h| format!(" (tx {})", middle_truncate(h, 18)));
            out.status_msg = Some(format!(
                "SEAL Sepolia transaction confirmed{suffix}. Export an updated 0600 backup."
            ));
        }
        _ => {}
    }
    out
}

impl WorkspaceWindow {
    fn run_seal_job(&self, job: SealJob, cx: &mut Context<Self>) {
        if !matches!(job, SealJob::LoadDisk)
            && (self.service.is_fixture_mode() || self.is_any_break_ui_active(cx))
        {
            return self.pf_update(cx, |s| {
                s.set_error("Leave preview or fixture mode before running live SEAL actions.");
            });
        }
        let Ok(snap0) = self.service.snapshot() else {
            return;
        };
        let (sgen, epoch, is_net) = (
            snap0.service_generation,
            snap0.policy_epoch,
            job.is_network(),
        );
        if snap0.locked || (is_net && (!funds_session_open(&snap0) || !snap0.tor_available)) {
            let msg = pick(
                is_net,
                "Unlock Private Funds and connect Tor before running SEAL network actions.",
                "Unlock Private Funds first.",
            );
            return self.pf_update(cx, |s| s.set_error(msg));
        }
        let (ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            if s.seal.active_job.is_some() {
                return (s.ui_generation, 0);
            }
            let seq = s.next_async_seq();
            s.seal.active_job = Some((seq, job.label()));
            s.seal.active_is_network = is_net;
            s.error_banner = None;
            (s.ui_generation, seq)
        });
        if seq == 0 {
            return;
        }
        cx.notify();

        let data_dir = self.service.data_dir();
        let new_picker = matches!(job, SealJob::ExportBackup)
            .then(|| cx.prompt_for_new_path(&data_dir, Some("seal-sepolia-backup.json")));
        let open_picker = match job {
            SealJob::PickAndPinBinary { .. } => Some(("Select local seal binary", false)),
            SealJob::VerifyBackupFile => Some(("Select encrypted SEAL backup", false)),
            SealJob::AccountImportBackup => Some(("Import encrypted SEAL backup", false)),
            SealJob::ImportPayment => Some(("Import SEAL payment file", false)),
            _ => None,
        }
        .map(|(prompt, dirs)| {
            cx.prompt_for_paths(PathPromptOptions {
                files: !dirs,
                directories: dirs,
                multiple: false,
                prompt: Some(prompt.into()),
            })
        });

        let svc = self.service.clone();
        let fence = move |svc: &DesktopService| {
            svc.snapshot().ok().filter(|s| {
                !s.locked
                    && (s.service_generation, s.policy_epoch) == (sgen, epoch)
                    && (!is_net || (funds_session_open(s) && s.tor_available))
            })
        };

        let is_load_disk = matches!(job, SealJob::LoadDisk);
        let marks_stale = job.marks_backup_stale();
        let work = async move {
            let dir = svc.data_dir();
            let wdir = seal_work_dir(&dir);
            let dep = deployment_id();
            let picked_new = match new_picker {
                Some(rx) => match rx.await.unwrap_or(Ok(None)).map_err(|e| e.to_string())? {
                    Some(p) => Some(p),
                    None => return Ok::<Option<SealJobOutcome>, String>(None),
                },
                None => None,
            };
            let picked_open = match open_picker {
                Some(rx) => match rx.await.unwrap_or(Ok(None)).map_err(|e| e.to_string())? {
                    Some(paths) => match paths.into_iter().next() {
                        Some(p) => Some(p),
                        None => return Ok(None),
                    },
                    None => return Ok(None),
                },
                None => None,
            };
            let live =
                fence(&svc).ok_or("Session or Tor policy changed; SEAL action cancelled.")?;

            if let Some(prompt) = job.presence_prompt() {
                svc.confirm_seal_action(prompt, sgen).await?;
                fence(&svc).ok_or("Session changed after owner confirmation.")?;
            }

            match &job {
                SealJob::LoadDisk => {
                    let disk = load_disk_state_readonly(&dir);
                    let signer = seal_signer_status(&dir, &wdir).ok();
                    let (binary, binary_note) = match resolve_pinned_seal_binary(&dir, &disk) {
                        Ok(b) => (b, None),
                        Err(e) => (None, Some(e)),
                    };
                    return Ok(Some(SealJobOutcome {
                        disk: Some(disk),
                        binary,
                        binary_note,
                        signer,
                        ..Default::default()
                    }));
                }
                SealJob::PickAndPinBinary { expected_sha } => {
                    let path = picked_open.ok_or("Select a local seal binary.")?;
                    let clean_sha = expected_sha
                        .trim()
                        .strip_prefix("sha256:")
                        .unwrap_or(expected_sha.trim())
                        .to_ascii_lowercase();
                    let verified = verify_pinned_binary(&path.to_string_lossy(), &clean_sha)
                        .map_err(|e| e.message)?;
                    let disk = mutate_disk_state(&dir, |st| {
                        st.binary_path = Some(verified.executable_path.clone());
                        st.binary_sha256 = Some(verified.sha256_hex.clone());
                    })?;
                    return Ok(Some(SealJobOutcome {
                        disk: Some(disk),
                        binary: Some((verified.clone(), SealBinarySource::LocalPin)),
                        status_msg: Some(format!(
                            "Pinned verified SEAL binary (sha256:{}…).",
                            &verified.sha256_hex[..12]
                        )),
                        ..Default::default()
                    }));
                }
                SealJob::ProvisionSigner => {
                    let status = provision_seal_signer(&dir, &wdir).map_err(|e| e.message)?;
                    let addr = status.address.clone().unwrap_or_default();
                    return Ok(Some(SealJobOutcome {
                        signer: Some(status),
                        status_msg: Some(format!(
                            "Created dedicated SEAL Sepolia signer {addr}. Fund with Sepolia ETH/tokens to deposit."
                        )),
                        ..Default::default()
                    }));
                }
                SealJob::VerifyBackupFile => {
                    let path = picked_open.ok_or("Select an encrypted SEAL backup.")?;
                    let disk = load_disk_state_readonly(&dir);
                    let Some((bin, _)) = resolve_pinned_seal_binary(&dir, &disk)? else {
                        return Err(
                            "Install anon_funds_seal or pin a verified local seal binary first."
                                .into(),
                        );
                    };
                    let rec = verify_backup_file(&path.to_string_lossy()).map_err(|e| e.message)?;
                    if !u32::from_str_radix(&rec.mode_octal, 8).is_ok_and(|m| (m & 0o077) == 0) {
                        return Err(format!(
                            "Refused backup (mode {}): owner-only 0600 permissions required.",
                            rec.mode_octal
                        ));
                    }
                    let disk = record_verified_backup(&dir, &dep, &rec, &bin.sha256_hex)?;
                    return Ok(Some(SealJobOutcome {
                        disk: Some(disk),
                        status_msg: Some(format!(
                            "Verified encrypted 0600 SEAL backup ({} bytes, sha256:{}…).",
                            rec.bytes,
                            &rec.sha256_hex[..12.min(rec.sha256_hex.len())]
                        )),
                        ..Default::default()
                    }));
                }
                _ => {}
            }

            let disk = load_disk_state_readonly(&dir);
            let Some((bin, _)) = resolve_pinned_seal_binary(&dir, &disk)? else {
                return Err(
                    "Install the signed anon_funds_seal pack or pin a verified local seal binary first."
                        .into(),
                );
            };
            let Some((_, key)) = load_seal_signer_key(&dir, &wdir).map_err(|e| e.message)? else {
                return Err("Create a dedicated SEAL Sepolia signer in Overview first.".into());
            };
            let tor_proxy = if is_net {
                let ep = probe_private_funds_tor_socks(&dir)
                    .ok_or("Cloak's isolated Tor SOCKS transport is not reachable.")?;
                Some(ep)
            } else {
                None
            };

            let _prover_guard = if job.needs_prover_lease() {
                let lease = svc
                    .acquire_prover_lease("seal-prover", PROVER_MIN_HEADROOM_BYTES)
                    .map_err(|e| e.to_string())?;
                Some(ProverLeaseGuard {
                    svc: svc.clone(),
                    lease_id: lease.lease_id,
                })
            } else {
                None
            };
            let reserved = svc
                .prover_reserved_bytes()
                .saturating_sub(if _prover_guard.is_some() {
                    PROVER_MIN_HEADROOM_BYTES
                } else {
                    0
                });
            let (action, backup_dest, words_opt) = match &job {
                SealJob::SyncBalances => (SealAction::Balance, None, None),
                SealJob::AccountNew => (
                    SealAction::AccountNew {
                        words_out: String::new(),
                    },
                    None,
                    None,
                ),
                SealJob::AccountImportWords { words } => (
                    SealAction::AccountImportWords {
                        words_file: String::new(),
                    },
                    None,
                    Some(words.clone()),
                ),
                SealJob::AccountImportBackup => {
                    let p = picked_open.ok_or("Select a SEAL backup file.")?;
                    (
                        SealAction::AccountImportBackup {
                            input_path: p.to_string_lossy().into_owned(),
                        },
                        None,
                        None,
                    )
                }
                SealJob::ExportBackup => {
                    let p = picked_new.ok_or("Choose a destination for the 0600 SEAL backup.")?;
                    (
                        SealAction::AccountExport {
                            output_path: String::new(),
                        },
                        Some(p.to_string_lossy().into_owned()),
                        None,
                    )
                }
                SealJob::QuoteDeposit { pos, amount_atomic } => (
                    SealAction::Deposit {
                        position: pos.id.clone(),
                        amount_atomic: amount_atomic.clone(),
                        min_shares: None,
                        execute: false,
                    },
                    None,
                    None,
                ),
                SealJob::ExecuteDeposit {
                    pos,
                    amount_atomic,
                    min_shares,
                } => (
                    SealAction::Deposit {
                        position: pos.id.clone(),
                        amount_atomic: amount_atomic.clone(),
                        min_shares: Some(min_shares.clone()),
                        execute: true,
                    },
                    None,
                    None,
                ),
                SealJob::QuoteConvert { src, dst, shares } => (
                    SealAction::Convert {
                        source: src.id.clone(),
                        destination: dst.id.clone(),
                        shares: shares.clone(),
                        min_shares: None,
                        execute: false,
                    },
                    None,
                    None,
                ),
                SealJob::ExecuteConvert {
                    src,
                    dst,
                    shares,
                    min_shares,
                } => (
                    SealAction::Convert {
                        source: src.id.clone(),
                        destination: dst.id.clone(),
                        shares: shares.clone(),
                        min_shares: Some(min_shares.clone()),
                        execute: true,
                    },
                    None,
                    None,
                ),
                SealJob::QuoteWithdraw {
                    pos,
                    shares,
                    recipient,
                } => (
                    SealAction::Withdraw {
                        position: pos.id.clone(),
                        shares: shares.clone(),
                        recipient_evm: recipient.clone(),
                        min_assets: None,
                        execute: false,
                    },
                    None,
                    None,
                ),
                SealJob::ExecuteWithdraw {
                    pos,
                    shares,
                    recipient,
                    min_assets,
                } => (
                    SealAction::Withdraw {
                        position: pos.id.clone(),
                        shares: shares.clone(),
                        recipient_evm: recipient.clone(),
                        min_assets: Some(min_assets.clone()),
                        execute: true,
                    },
                    None,
                    None,
                ),
                SealJob::PlanConsolidate { pos } => (
                    SealAction::Consolidate {
                        position: pos.id.clone(),
                        execute: false,
                    },
                    None,
                    None,
                ),
                SealJob::ExecuteConsolidate { pos } => (
                    SealAction::Consolidate {
                        position: pos.id.clone(),
                        execute: true,
                    },
                    None,
                    None,
                ),
                SealJob::PlanSend {
                    pos,
                    shares,
                    recipient_seal,
                    direct,
                } => (
                    SealAction::PaymentSend {
                        position: pos.id.clone(),
                        shares: shares.clone(),
                        recipient_seal: recipient_seal.clone(),
                        output_path: String::new(),
                        direct_final: *direct,
                        execute: false,
                    },
                    None,
                    None,
                ),
                SealJob::ExecuteSend {
                    pos,
                    shares,
                    recipient_seal,
                    direct,
                } => (
                    SealAction::PaymentSend {
                        position: pos.id.clone(),
                        shares: shares.clone(),
                        recipient_seal: recipient_seal.clone(),
                        output_path: String::new(),
                        direct_final: *direct,
                        execute: true,
                    },
                    None,
                    None,
                ),
                SealJob::ImportPayment => {
                    let p = picked_open.ok_or("Select a SEAL payment file.")?;
                    (
                        SealAction::PaymentImport {
                            input_path: p.to_string_lossy().into_owned(),
                        },
                        None,
                        None,
                    )
                }
                SealJob::ClaimPayment { commitment } => (
                    SealAction::PaymentClaim {
                        commitment: commitment.clone(),
                        execute: true,
                    },
                    None,
                    None,
                ),
                SealJob::ReclaimPayment { commitment } => (
                    SealAction::PaymentReclaim {
                        commitment: commitment.clone(),
                        execute: true,
                    },
                    None,
                    None,
                ),
                SealJob::RfqPrecommitment { pos } => (
                    SealAction::RfqPrecommitment {
                        position: pos.id.clone(),
                    },
                    None,
                    None,
                ),
                _ => unreachable!(),
            };

            let req = SealExecuteRequest {
                action,
                binary_path: bin.executable_path.clone(),
                expected_binary_sha256: bin.sha256_hex.clone(),
                work_dir: wdir.to_string_lossy().into_owned(),
                security_profile: live.security_profile,
                offline_session_enforced: live.offline_session_enforced,
                tor_socks_proxy: tor_proxy.clone(),
                rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
                signer_key_hex: Some(key.as_str().to_owned()),
                recovery_words: words_opt,
                backup_dest_path: backup_dest,
                touch_id_confirmed: job.presence_prompt().is_some(),
                host_ram_bytes: Some(host_ram_bytes()),
                active_governor_bytes: Some(reserved),
                timeout_secs: Some(if job.needs_prover_lease() { 180 } else { 90 }),
            };
            let rt = svc.runtime_bridge().handle().clone();
            let exec_res = rt
                .spawn(execute_confined(req))
                .await
                .map_err(|_| "SEAL worker task panicked.")?;
            let res = match exec_res {
                Ok(r) => r,
                Err(e) => {
                    if e.code == "seal_post_broadcast_error" {
                        let _ = mark_backup_stale_on_disk(
                            &dir,
                            &dep,
                            "Post-broadcast interruption — export a fresh 0600 backup.",
                        );
                    }
                    return Err(e.message);
                }
            };
            let mut own_addr = extract_payment_address(&res.data);
            if matches!(job, SealJob::SyncBalances) && own_addr.is_none() && fence(&svc).is_some() {
                let addr_req = SealExecuteRequest {
                    action: SealAction::AccountAddress,
                    binary_path: bin.executable_path.clone(),
                    expected_binary_sha256: bin.sha256_hex.clone(),
                    work_dir: wdir.to_string_lossy().into_owned(),
                    security_profile: live.security_profile,
                    offline_session_enforced: live.offline_session_enforced,
                    tor_socks_proxy: tor_proxy,
                    rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
                    signer_key_hex: Some(key.as_str().to_owned()),
                    recovery_words: None,
                    backup_dest_path: None,
                    touch_id_confirmed: false,
                    host_ram_bytes: Some(host_ram_bytes()),
                    active_governor_bytes: Some(reserved),
                    timeout_secs: Some(45),
                };
                if let Ok(Ok(addr_res)) = rt.spawn(execute_confined(addr_req)).await {
                    own_addr = extract_payment_address(&addr_res.data);
                }
            }
            let updated_disk = if let Some(ref rec) = res.backup_receipt {
                record_verified_backup(&dir, &dep, rec, &bin.sha256_hex).ok()
            } else if res.broadcast_attempted || job.marks_backup_stale() {
                mark_backup_stale_on_disk(
                    &dir,
                    &dep,
                    "Activity occurred after last export — export a fresh 0600 backup.",
                )
            } else {
                None
            };
            let mut out = build_exec_outcome(&job, res, updated_disk);
            if out.own_seal_address.is_none() {
                out.own_seal_address = own_addr;
            }
            Ok(Some(out))
        };

        cx.spawn(async move |weak, cx| {
            let result = cx.background_executor().spawn(work).await;
            let _ = weak.update(cx, |this, cx| {
                this.pf_update(cx, |s| {
                    let cleared = s.seal.active_job.take_if(|(q, _)| *q == seq).is_some();
                    if cleared {
                        s.seal.active_is_network = false;
                    }
                    if !cleared || s.ui_generation != ui_gen || fence(&this.service).is_none() {
                        return;
                    }
                    match result {
                        Ok(Some(out)) => {
                            let dep = deployment_id();
                            if let Some(d) = out.disk {
                                s.preview.seal_backup_gate = backup_gate_for(&d, &dep);
                                s.seal.disk = d;
                            }
                            if out.binary.is_some() || is_load_disk {
                                s.seal.resolved_binary = out.binary;
                                s.seal.binary_note = out.binary_note;
                            }
                            if let Some(sg) = out.signer {
                                s.seal.signer = Some(sg);
                            }
                            if let Some(b) = out.balances {
                                s.seal.balances = Some(b);
                            }
                            if let Some(a) = out.own_seal_address {
                                s.seal.own_seal_address = Some(a);
                            }
                            if let Some(w) = out.recovery_words {
                                wipe_opt_secret(&mut s.seal.one_time_recovery_words);
                                s.seal.one_time_recovery_words = Some(w);
                            }
                            if let Some(q) = out.quote {
                                s.seal.quote = Some(q);
                            } else if marks_stale {
                                s.seal.quote = None;
                            }
                            if let Some(dr) = out.dry_run_summary {
                                s.seal.last_dry_run_summary = Some(dr);
                            }
                            if let Some(pf) = out.payment_file {
                                s.seal.last_payment_file = Some(pf);
                            }
                            if let Some(pre) = out.rfq_precommitment {
                                s.seal.last_rfq_precommitment = Some(pre);
                            }
                            if out.clear_words_draft {
                                wipe_secret_string(&mut s.seal.words_draft);
                                s.seal.pending_sync_inputs = true;
                            }
                            if let Some(msg) = out.status_msg {
                                s.set_status(msg);
                            }
                        }
                        Ok(None) => {}
                        Err(err) => {
                            let dep = deployment_id();
                            let refreshed = load_disk_state_readonly(&this.service.data_dir());
                            s.preview.seal_backup_gate = backup_gate_for(&refreshed, &dep);
                            s.seal.disk = refreshed;
                            s.set_error(err);
                        }
                    }
                });
            });
        })
        .detach();
    }

    fn seal_action_btn(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        style: Btn,
        disabled: bool,
        job: SealJob,
        cx: &Context<Self>,
    ) -> gpui_kit::component::button::Button {
        btn(
            id,
            label,
            style,
            disabled,
            cx.listener(move |t, _, _, cx| t.run_seal_job(job.clone(), cx)),
        )
    }

    pub(super) fn panel_seal_view(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        let (st, sess) = (panel.state, panel.session);
        let sl = &st.seal;
        let locked = sess.locked;
        let busy = sl.active_job.is_some();
        let net_ok = panel.policy.network_allowed && sess.tor_available && !locked;
        let live_ok = !self.service.is_fixture_mode() && !self.is_any_break_ui_active(cx);
        let h = st.privacy_shield_hidden || locked;
        let reserved = self.service.prover_reserved_bytes();
        let reg = registry_snapshot_with_reserved(host_ram_bytes(), reserved);
        let positions = &reg.pins.positions;
        let pairs = convertible_pairs(positions);
        let pos = &positions[sl.selected_pos_idx.min(positions.len().saturating_sub(1))];
        let has_bin = sl.resolved_binary.is_some();
        let has_signer = sl.signer.as_ref().is_some_and(|s| s.configured);
        let ready_net = net_ok && live_ok && has_bin && has_signer && !busy;
        let ready_offline = !locked && live_ok && has_bin && has_signer && !busy;

        let win_id = self.window_id.clone();
        let need_sync = sl.pending_sync_inputs;
        let need_load = !sl.disk_load_started && !locked && !busy;
        let ws_weak = cx.weak_entity();
        let mount = window_mount_hook(move |window, cx| {
            let _ = ws_weak.update(cx, |this, cx| {
                ensure_seal_inputs(window, cx, &win_id);
                if need_sync {
                    sync_seal_inputs(window, cx, &win_id);
                }
                if need_load {
                    update_window_state(cx, &win_id, |s| s.seal.disk_load_started = true);
                    this.run_seal_job(SealJob::LoadDisk, cx);
                }
            });
        });

        let tabs = choice_bar(
            "seal-tab",
            sl.tab,
            &[
                (SealTab::Overview, "Overview"),
                (SealTab::DepositEarn, "Deposit & Earn"),
                (SealTab::SendSwap, "Send & Swap"),
                (SealTab::Backup, "Backup & Recovery"),
            ],
            &self.window_id,
            |s, tab| {
                if s.seal.tab != tab {
                    s.seal.tab = tab;
                    s.seal.invalidate_staged();
                }
            },
            cx,
        );

        let bkp_entry = sl.disk.backups_by_deployment.get(&reg.pins.deployment_id);
        let bkp_metric = match &st.preview.seal_backup_gate {
            SealBackupGate::VerifiedByBinary { .. } => "Verified (0600)".into(),
            SealBackupGate::ExportedUnverified { .. } => "Export Fresh Backup".into(),
            SealBackupGate::NotExported => "Not Exported".into(),
        };
        let ram_avail = format_bytes(reg.prover_memory.available_headroom_bytes);
        let metrics = vec![
            (
                "Network",
                format!("Sepolia ({SEPOLIA_CHAIN_ID})"),
                pick(SEAL_MAINNET_AUDITED, "Audited", "Mainnet locked off"),
            ),
            (
                "Prover RAM",
                ram_avail,
                pick(
                    reg.prover_memory.sufficient,
                    "Need >= 750 MiB",
                    "Pause local AI",
                ),
            ),
            ("Backup Gate", bkp_metric, "0600 archive"),
        ];

        let mut rows: Vec<AnyElement> = vec![self.rail_runtime_status_row(st, cx)];
        if let Some((_, active_lbl)) = sl.active_job {
            let cancel_btn = v_btn(
                "seal-cancel-worker",
                "Cancel Worker",
                Btn::Ghost,
                false,
                |t, cx| {
                    let _ =
                        cancel_work_dir_executions(&seal_work_dir(&t.service.data_dir()), false);
                    t.pf_update(cx, |s| {
                        s.seal.cancel_in_flight();
                        s.set_status("Stopped active SEAL worker.");
                    });
                },
                cx,
            );
            rows.push(pf_row("Active SEAL Worker", active_lbl, cancel_btn, cx));
        }

        match sl.tab {
            SealTab::Overview => {
                if let Some(pack) = find_spec(SEAL_PACK_ID) {
                    let policy = PackPolicy::from_session(sess);
                    let snap = RuntimePacksGlobal::sync_and_snapshot(
                        &self.window_id,
                        &self.service.data_dir(),
                        policy,
                        cx,
                    );
                    if let Some(pst) = snap.statuses.get(SEAL_PACK_ID) {
                        let pv = pack_action_view(pack, pst, policy);
                        let pbtn = Self::render_runtime_pack_action_btn(
                            pack,
                            &pv,
                            "seal-pack",
                            Btn::Ghost,
                            cx,
                        );
                        rows.push(pf_row(
                            "SEAL Runtime Pack (anon_funds_seal)",
                            pv.detail,
                            pbtn,
                            cx,
                        ));
                    }
                }
                let bin_sub = match &sl.resolved_binary {
                    Some((v, src)) => format!(
                        "{} · sha256:{}… · {}",
                        src.label(),
                        &v.sha256_hex[..12],
                        middle_truncate(&v.executable_path, 48)
                    ),
                    None => sl.binary_note.clone().unwrap_or_else(|| {
                        "No verified seal binary yet. Install anon_funds_seal above or enter a 64-hex SHA-256 pin and pick a local binary."
                            .into()
                    }),
                };
                if let Some(inp) = &sl.inputs {
                    rows.push(input_strip(
                        div()
                            .flex_1()
                            .min_w(px(260.))
                            .child(Input::new(&inp.pin_sha).id("seal-pin-sha")),
                    ));
                }
                let pin_ok = sl
                    .pin_sha_draft
                    .trim()
                    .strip_prefix("sha256:")
                    .unwrap_or(sl.pin_sha_draft.trim())
                    .len()
                    == 64;
                let pick_btn = self.seal_action_btn(
                    "seal-pick-bin",
                    "Pick & Pin Local Binary…",
                    Btn::Ghost,
                    locked || busy || !live_ok || !pin_ok,
                    SealJob::PickAndPinBinary {
                        expected_sha: sl.pin_sha_draft.clone(),
                    },
                    cx,
                );
                let rescan_btn = self.seal_action_btn(
                    "seal-rescan-disk",
                    "Rescan",
                    Btn::Ghost,
                    locked || busy,
                    SealJob::LoadDisk,
                    cx,
                );
                rows.push(selectable_row(
                    "seal-binary-row",
                    "Verified SEAL Worker Binary",
                    bin_sub,
                    has_bin,
                    btn_pair(rescan_btn, pick_btn),
                    cx,
                ));
                rows.push(kv_sub(
                    "OS Process Confinement",
                    seal_confinement_summary(),
                    "Loopback RPC",
                    cx,
                ));
                let signer_sub = match &sl.signer {
                    Some(sg) if sg.configured => format!(
                        "{} · {} (fund with Sepolia ETH for gas/deposits)",
                        mask_if_shielded(sg.address.as_deref().unwrap_or("—"), h),
                        sg.backing.label
                    ),
                    _ => "Dedicated Sepolia secp256k1 signer sealed in Cloak SecretStore.".into(),
                };
                let signer_btn = if has_signer {
                    let addr = sl
                        .signer
                        .as_ref()
                        .and_then(|s| s.address.clone())
                        .unwrap_or_default();
                    v_btn(
                        "seal-copy-signer",
                        "Copy Signer",
                        Btn::Ghost,
                        locked,
                        move |t, cx| {
                            copy_owned_secret_to_clipboard(cx, &t.window_id, &t.service, &addr)
                        },
                        cx,
                    )
                } else {
                    self.seal_action_btn(
                        "seal-provision-signer",
                        "Create Sepolia Signer",
                        Btn::Primary,
                        locked || busy || !live_ok,
                        SealJob::ProvisionSigner,
                        cx,
                    )
                };
                rows.push(selectable_row(
                    "seal-signer-row",
                    "Sepolia Signer Custody",
                    signer_sub,
                    has_signer,
                    signer_btn,
                    cx,
                ));
                rows.push(readout_row(
                    "seal-contracts",
                    format!(
                        "Pinned Sepolia Deployment ({} code hashes · {} positions)",
                        reg.pinned_code_hash_count,
                        positions.len()
                    ),
                    format!("Pool {SEPOLIA_POOL}\nRFQ {SEPOLIA_RFQ_ADAPTER}"),
                    "Zero ASPs",
                    cx,
                ));
                let sync_btn = self.seal_action_btn(
                    "seal-sync",
                    "Sync Balances via Tor",
                    Btn::Primary,
                    !ready_net,
                    SealJob::SyncBalances,
                    cx,
                );
                let sync_sub = sl.balances.as_ref().map_or_else(
                    || "Sync Sepolia balances, notes, and pending payments over Tor.".into(),
                    |b| {
                        format!(
                            "Block {} · {} notes ({} reserved) · {} payments",
                            b.block,
                            b.note_count,
                            b.reserved_note_count,
                            b.payments.len()
                        )
                    },
                );
                rows.push(pf_row("Shielded Wallet Sync", sync_sub, sync_btn, cx));
                if let Some(ref own) = sl.own_seal_address {
                    rows.push(self.render_receive_qr_row(
                        "seal-own-address",
                        "Your Private SEAL Receive Address (SEAL_…)",
                        own,
                        panel,
                        cx,
                    ));
                }
                if let Some(ref snap) = sl.balances {
                    let mut append_bal = |label: &str, list: &[SealBalanceRow]| {
                        for (ix, row) in list.iter().enumerate() {
                            if row.shares == "0" && row.assets == "0" {
                                continue;
                            }
                            let amt = format!(
                                "{} {}",
                                format_atomic(&row.assets, row.decimals),
                                row.symbol
                            );
                            rows.push(readout_row(
                                format!("seal-bal-{label}-{ix}"),
                                format!("{} · {}", row.symbol, label),
                                format!(
                                    "Shares: {}",
                                    mask_if_shielded(&format_atomic(&row.shares, row.decimals), h)
                                ),
                                mask_if_shielded(&amt, h),
                                cx,
                            ));
                        }
                    };
                    append_bal("Private Cash", &snap.idle_balances);
                    append_bal("Private Aave Earn", &snap.aave_earn_balances);
                    for (ix, pm) in snap.payments.iter().take(8).enumerate() {
                        let is_in = pm.direction.eq_ignore_ascii_case("incoming")
                            || pm.direction.eq_ignore_ascii_case("received");
                        let act_btn_el = self.seal_action_btn(
                            format!("seal-pm-act-{ix}"),
                            pick(is_in, "Claim", "Reclaim (7d+)"),
                            Btn::Ghost,
                            !ready_net || !reg.prover_memory.sufficient,
                            if is_in {
                                SealJob::ClaimPayment {
                                    commitment: pm.commitment.clone(),
                                }
                            } else {
                                SealJob::ReclaimPayment {
                                    commitment: pm.commitment.clone(),
                                }
                            },
                            cx,
                        );
                        rows.push(pf_row(
                            format!("Pending Payment · {} ({})", pm.direction, pm.status),
                            format!(
                                "{} · shares {}",
                                middle_truncate(&pm.commitment, 22),
                                mask_if_shielded(&pm.shares, h)
                            ),
                            act_btn_el,
                            cx,
                        ));
                    }
                }
            }

            SealTab::DepositEarn => {
                let pos_opts: Vec<(usize, String)> = positions
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (i, pos_label(p)))
                    .collect();
                let (wid_p, weak_p) = (self.window_id.clone(), cx.weak_entity());
                let pos_bar = wrap_bar().children(pos_opts.into_iter().map(|(idx, lbl)| {
                    let active = idx == sl.selected_pos_idx;
                    let (w, wk) = (wid_p.clone(), weak_p.clone());
                    act_btn(
                        format!("seal-pos-{idx}"),
                        lbl,
                        if active { Btn::Primary } else { Btn::Ghost },
                        move |_, _, cx| {
                            update_window_state(cx, &w, |s| {
                                s.seal.selected_pos_idx = idx;
                                s.seal.invalidate_staged();
                            });
                            let _ = wk.update(cx, |_, cx| cx.notify());
                        },
                    )
                }));
                rows.push(pf_row(
                    format!(
                        "Active Position ({} · {} decimals)",
                        pos_label(pos),
                        pos.decimals
                    ),
                    format!("Token {}", middle_truncate(&pos.token, 26)),
                    pos_bar,
                    cx,
                ));
                if let Some(inp) = &sl.inputs {
                    rows.push(input_strip(
                        wrap_bar()
                            .child(
                                div()
                                    .w(px(180.))
                                    .child(Input::new(&inp.amount).id("seal-de-amt")),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(220.))
                                    .child(Input::new(&inp.recipient).id("seal-de-recip")),
                            ),
                    ));
                }
                let amt_res = parse_positive_decimal_units(&sl.amount_draft, pos.decimals);
                let amt_atomic = amt_res.as_ref().map(|u| u.to_dec_string()).ok();
                let dep_q = amt_atomic.as_deref().and_then(|a| {
                    sl.quote
                        .as_ref()
                        .filter(|q| q.is_fresh(SealQuoteKind::Deposit, &pos.id, None, a, None))
                });
                rows.push(pf_row(
                    format!("1. Public Deposit → {}", pos_label(pos)),
                    dep_q.map_or_else(
                        || {
                            "Deposits are public on Sepolia. Quote minShares before executing."
                                .into()
                        },
                        |q| {
                            format!(
                                "Quote ready: {} → min {} shares (expires <120s).",
                                format_atomic(&q.quoted_out_atomic, q.out_decimals),
                                format_atomic(&q.min_out_atomic, q.out_decimals)
                            )
                        },
                    ),
                    btn_pair(
                        self.seal_action_btn(
                            "seal-quote-dep",
                            "Quote Deposit",
                            Btn::Ghost,
                            !ready_net || amt_atomic.is_none(),
                            SealJob::QuoteDeposit {
                                pos: pos.clone(),
                                amount_atomic: amt_atomic.clone().unwrap_or_default(),
                            },
                            cx,
                        ),
                        self.seal_action_btn(
                            "seal-exec-dep",
                            "Execute Deposit",
                            Btn::Primary,
                            !ready_net || dep_q.is_none() || !reg.prover_memory.sufficient,
                            SealJob::ExecuteDeposit {
                                pos: pos.clone(),
                                amount_atomic: amt_atomic.clone().unwrap_or_default(),
                                min_shares: dep_q
                                    .map_or_else(String::new, |q| q.min_out_atomic.clone()),
                            },
                            cx,
                        ),
                    ),
                    cx,
                ));
                if let Some(&(src_i, dst_i)) =
                    pairs.get(sl.convert_pair_idx.min(pairs.len().saturating_sub(1)))
                {
                    let (src_p, dst_p) = (&positions[src_i], &positions[dst_i]);
                    let (wid_c, weak_c) = (self.window_id.clone(), cx.weak_entity());
                    let conv_bar =
                        wrap_bar().children(pairs.iter().enumerate().map(|(pi, &(si, di))| {
                            let lbl = format!(
                                "{} → {}",
                                pos_label(&positions[si]),
                                pick(positions[di].mode == "aave", "Aave", "Cash")
                            );
                            let (w, wk) = (wid_c.clone(), weak_c.clone());
                            act_btn(
                                format!("seal-conv-pair-{pi}"),
                                lbl,
                                if pi == sl.convert_pair_idx {
                                    Btn::Primary
                                } else {
                                    Btn::Ghost
                                },
                                move |_, _, cx| {
                                    update_window_state(cx, &w, |s| {
                                        s.seal.convert_pair_idx = pi;
                                        s.seal.invalidate_staged();
                                    });
                                    let _ = wk.update(cx, |_, cx| cx.notify());
                                },
                            )
                        }));
                    rows.push(pf_row(
                        "2. Private Cash ↔ Aave Earn (Convertible Assets Only)",
                        "WETH & WBTC have idle mode only and are excluded.",
                        conv_bar,
                        cx,
                    ));
                    let conv_amt = parse_positive_decimal_units(&sl.amount_draft, src_p.decimals)
                        .ok()
                        .map(|u| u.to_dec_string());
                    let conv_q = conv_amt.as_deref().and_then(|a| {
                        sl.quote.as_ref().filter(|q| {
                            q.is_fresh(SealQuoteKind::Convert, &src_p.id, Some(&dst_p.id), a, None)
                        })
                    });
                    rows.push(pf_row(
                        format!("Convert {} → {}", pos_label(src_p), pos_label(dst_p)),
                        conv_q.map_or_else(
                            || "Quote destination shares before proving conversion.".into(),
                            |q| {
                                format!(
                                    "Quote ready: min {} {} shares.",
                                    format_atomic(&q.min_out_atomic, q.out_decimals),
                                    q.out_symbol
                                )
                            },
                        ),
                        btn_pair(
                            self.seal_action_btn(
                                "seal-quote-conv",
                                "Quote Convert",
                                Btn::Ghost,
                                !ready_net || conv_amt.is_none(),
                                SealJob::QuoteConvert {
                                    src: src_p.clone(),
                                    dst: dst_p.clone(),
                                    shares: conv_amt.clone().unwrap_or_default(),
                                },
                                cx,
                            ),
                            self.seal_action_btn(
                                "seal-exec-conv",
                                "Execute Convert",
                                Btn::Primary,
                                !ready_net || conv_q.is_none() || !reg.prover_memory.sufficient,
                                SealJob::ExecuteConvert {
                                    src: src_p.clone(),
                                    dst: dst_p.clone(),
                                    shares: conv_amt.clone().unwrap_or_default(),
                                    min_shares: conv_q
                                        .map_or_else(String::new, |q| q.min_out_atomic.clone()),
                                },
                                cx,
                            ),
                        ),
                        cx,
                    ));
                }
                let wd_recip = if sl.recipient_draft.trim().is_empty() {
                    Ok(None)
                } else {
                    parse_nonzero_evm_addr(&sl.recipient_draft).map(Some)
                };
                let wd_recip_low = wd_recip
                    .as_ref()
                    .ok()
                    .and_then(|o| o.as_ref().map(|r| r.to_ascii_lowercase()));
                let wd_q = amt_atomic.as_deref().and_then(|a| {
                    sl.quote.as_ref().filter(|q| {
                        q.is_fresh(
                            SealQuoteKind::Withdraw,
                            &pos.id,
                            None,
                            a,
                            wd_recip_low.as_deref(),
                        )
                    })
                });
                rows.push(pf_row(
                    format!("3. Public Withdraw from {}", pos_label(pos)),
                    wd_q.map_or_else(
                        || {
                            concat!(
                                "Leave recipient blank to withdraw to your Sepolia signer, ",
                                "or enter a 0x address.",
                            )
                            .into()
                        },
                        |q| {
                            format!(
                                "Quote ready: {} {} (min {}).",
                                format_atomic(&q.quoted_out_atomic, q.out_decimals),
                                q.out_symbol,
                                format_atomic(&q.min_out_atomic, q.out_decimals),
                            )
                        },
                    ),
                    btn_pair(
                        self.seal_action_btn(
                            "seal-quote-wd",
                            "Quote Withdraw",
                            Btn::Ghost,
                            !ready_net || amt_atomic.is_none() || wd_recip.is_err(),
                            SealJob::QuoteWithdraw {
                                pos: pos.clone(),
                                shares: amt_atomic.clone().unwrap_or_default(),
                                recipient: wd_recip.clone().unwrap_or(None),
                            },
                            cx,
                        ),
                        self.seal_action_btn(
                            "seal-exec-wd",
                            "Execute Withdraw",
                            Btn::Primary,
                            !ready_net || wd_q.is_none() || !reg.prover_memory.sufficient,
                            SealJob::ExecuteWithdraw {
                                pos: pos.clone(),
                                shares: amt_atomic.clone().unwrap_or_default(),
                                recipient: wd_recip.unwrap_or(None),
                                min_assets: wd_q
                                    .map_or_else(String::new, |q| q.min_out_atomic.clone()),
                            },
                            cx,
                        ),
                    ),
                    cx,
                ));
                rows.push(pf_row(
                    format!("4. Consolidate Notes ({})", pos_label(pos)),
                    sl.last_dry_run_summary.clone().unwrap_or_else(|| {
                        "Merges up to 8 smaller notes into one spendable note.".into()
                    }),
                    btn_pair(
                        self.seal_action_btn(
                            "seal-plan-cons",
                            "Plan Consolidate",
                            Btn::Ghost,
                            !ready_net,
                            SealJob::PlanConsolidate { pos: pos.clone() },
                            cx,
                        ),
                        self.seal_action_btn(
                            "seal-exec-cons",
                            "Consolidate",
                            Btn::Primary,
                            !ready_net || !reg.prover_memory.sufficient,
                            SealJob::ExecuteConsolidate { pos: pos.clone() },
                            cx,
                        ),
                    ),
                    cx,
                ));
            }

            SealTab::SendSwap => {
                if let Some(inp) = &sl.inputs {
                    rows.push(input_strip(
                        wrap_bar()
                            .child(
                                div()
                                    .w(px(160.))
                                    .child(Input::new(&inp.amount).id("seal-send-amt")),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(260.))
                                    .child(Input::new(&inp.recipient).id("seal-send-recip")),
                            ),
                    ));
                }
                let mode_bar = choice_strip(
                    "seal-send-mode",
                    &[(false, "Reclaimable (7 days)"), (true, "Final Direct")],
                    sl.send_direct_final,
                    {
                        let (w, wk) = (self.window_id.clone(), cx.weak_entity());
                        move |direct, _, cx| {
                            update_window_state(cx, &w, |s| {
                                s.seal.send_direct_final = direct;
                                s.seal.invalidate_staged();
                            });
                            let _ = wk.update(cx, |_, cx| cx.notify());
                        }
                    },
                );
                let val_sub = match &sl.recipient_validation {
                    Some(Ok(a)) => format!(
                        "Valid SPEC §4.13 address · {} (suite 0x{:02x})",
                        a.fingerprint, a.suite
                    ),
                    Some(Err(e)) => format!("Invalid SEAL address: {e}"),
                    None => format!(
                        "Active position: {} · Paste a 1,758-char SEAL_… recipient address.",
                        pos_label(pos)
                    ),
                };
                rows.push(pf_row(
                    "Payment Mode & Address Check",
                    val_sub,
                    mode_bar,
                    cx,
                ));
                let send_amt = parse_positive_decimal_units(&sl.amount_draft, pos.decimals)
                    .ok()
                    .map(|u| u.to_dec_string());
                let seal_ok = matches!(sl.recipient_validation, Some(Ok(_)));
                rows.push(pf_row(
                    format!("Private Send ({})", pos_label(pos)),
                    sl.last_dry_run_summary
                        .clone()
                        .unwrap_or_else(|| "Dry-run checks notes without broadcasting; Execute requires owner confirmation.".into()),
                    btn_pair(
                        self.seal_action_btn(
                            "seal-plan-send",
                            "Dry-Run Plan",
                            Btn::Ghost,
                            !ready_net || send_amt.is_none() || !seal_ok,
                            SealJob::PlanSend {
                                pos: pos.clone(),
                                shares: send_amt.clone().unwrap_or_default(),
                                recipient_seal: sl.recipient_draft.trim().to_owned(),
                                direct: sl.send_direct_final,
                            },
                            cx,
                        ),
                        self.seal_action_btn(
                            "seal-exec-send",
                            "Send Privately",
                            Btn::Primary,
                            !ready_net || send_amt.is_none() || !seal_ok || !reg.prover_memory.sufficient,
                            SealJob::ExecuteSend {
                                pos: pos.clone(),
                                shares: send_amt.unwrap_or_default(),
                                recipient_seal: sl.recipient_draft.trim().to_owned(),
                                direct: sl.send_direct_final,
                            },
                            cx,
                        ),
                    ),
                    cx,
                ));
                if let Some(ref pf) = sl.last_payment_file {
                    rows.push(readout_row(
                        "seal-last-payment-file",
                        "Last Exported Payment File",
                        pf.clone(),
                        "0600 JSON",
                        cx,
                    ));
                }
                rows.push(pf_row(
                    "Import Incoming Payment File",
                    "Import a peer payment JSON file so it appears in your claimable payments list.",
                    self.seal_action_btn(
                        "seal-import-payment",
                        "Import Payment File…",
                        Btn::Ghost,
                        !ready_net,
                        SealJob::ImportPayment,
                        cx,
                    ),
                    cx,
                ));
                let rfq_sub = sl.last_rfq_precommitment.clone().unwrap_or_else(|| {
                    concat!(
                        "Generates a real receiving precommitment for hosted RFQ makers. ",
                        "Live hosted quote discovery is not exposed in seal-cli yet; ",
                        "makers see requested positions, amounts, and accepted taker legs.",
                    )
                    .into()
                });
                let mut rfq_btns = h_flex().gap_1().child(self.seal_action_btn(
                    "seal-rfq-pre",
                    format!("Generate RFQ Precommitment ({})", pos.symbol),
                    Btn::Ghost,
                    !ready_net,
                    SealJob::RfqPrecommitment { pos: pos.clone() },
                    cx,
                ));
                if let Some(pre) = sl.last_rfq_precommitment.clone() {
                    rfq_btns = rfq_btns.child(v_btn(
                        "seal-copy-rfq",
                        "Copy",
                        Btn::Ghost,
                        locked,
                        move |t, cx| {
                            copy_owned_secret_to_clipboard(cx, &t.window_id, &t.service, &pre)
                        },
                        cx,
                    ));
                }
                rows.push(selectable_row(
                    "seal-rfq-row",
                    "Private Swap / RFQ Receiving Precommitment",
                    rfq_sub,
                    sl.last_rfq_precommitment.is_some(),
                    rfq_btns,
                    cx,
                ));
            }

            SealTab::Backup => {
                let bkp_sub = match bkp_entry {
                    Some(b) if b.stale_reason.is_some() => format!(
                        "{} (last: {})",
                        b.stale_reason.as_deref().unwrap_or_default(),
                        middle_truncate(&b.path, 42)
                    ),
                    Some(b) => format!(
                        "Verified 0600 archive {} · sha256:{}…",
                        middle_truncate(&b.path, 42),
                        &b.sha256_hex[..12.min(b.sha256_hex.len())]
                    ),
                    None => BACKUP_WARNING.into(),
                };
                let bkp_btns = wrap_bar()
                    .child(self.seal_action_btn(
                        "seal-export-backup",
                        "Export 0600 Backup…",
                        Btn::Primary,
                        !ready_offline,
                        SealJob::ExportBackup,
                        cx,
                    ))
                    .child(self.seal_action_btn(
                        "seal-verify-backup",
                        "Verify Backup…",
                        Btn::Ghost,
                        locked || busy || !live_ok || !has_bin,
                        SealJob::VerifyBackupFile,
                        cx,
                    ))
                    .child(self.seal_action_btn(
                        "seal-import-backup",
                        "Import Backup…",
                        Btn::Ghost,
                        !ready_net,
                        SealJob::AccountImportBackup,
                        cx,
                    ));
                rows.push(selectable_row(
                    "seal-backup-ops",
                    "Encrypted 0600 Backup (Export & Verify Work Offline)",
                    bkp_sub,
                    bkp_entry.is_some(),
                    bkp_btns,
                    cx,
                ));
                if let Some(words) = sl.one_time_recovery_words.clone() {
                    let copy_w = words.clone();
                    rows.push(selectable_row(
                        "seal-one-time-words",
                        "One-Time 24 Recovery Words (Save Now — Never Stored Plaintext)",
                        mask_if_shielded(&words, h),
                        true,
                        btn_pair(
                            v_btn(
                                "seal-copy-words",
                                "Copy (30s Scrub)",
                                Btn::Ghost,
                                locked,
                                move |t, cx| {
                                    copy_owned_secret_to_clipboard(
                                        cx,
                                        &t.window_id,
                                        &t.service,
                                        &copy_w,
                                    )
                                },
                                cx,
                            ),
                            v_btn(
                                "seal-wipe-words",
                                "Wipe From Screen",
                                Btn::Primary,
                                false,
                                |t, cx| {
                                    t.pf_update(cx, |s| {
                                        wipe_opt_secret(&mut s.seal.one_time_recovery_words)
                                    })
                                },
                                cx,
                            ),
                        ),
                        cx,
                    ));
                }
                if let Some(inp) = &sl.inputs {
                    rows.push(input_strip(
                        div()
                            .flex_1()
                            .min_w(px(280.))
                            .child(Input::new(&inp.words_in).id("seal-words-in")),
                    ));
                }
                let word_count = sl.words_draft.split_whitespace().count();
                rows.push(pf_row(
                    "Create or Restore 24-Word SEAL Account",
                    format!(
                        "24 words rebuild on-chain notes; encrypted backup restores memos & RFQ legs ({word_count}/24 words entered)."
                    ),
                    btn_pair(
                        self.seal_action_btn(
                            "seal-account-new",
                            "Create New Account",
                            Btn::Ghost,
                            !ready_net,
                            SealJob::AccountNew,
                            cx,
                        ),
                        self.seal_action_btn(
                            "seal-import-words",
                            "Restore 24 Words",
                            Btn::Primary,
                            !ready_net || word_count != 24,
                            SealJob::AccountImportWords { words: sl.words_draft.clone() },
                            cx,
                        ),
                    ),
                    cx,
                ));
            }
        }

        let body = rail_stack(
            Some((
                NoticeTone::SecurityOrange,
                pick(
                    SEAL_MAINNET_AUDITED,
                    "SEAL Audited Build",
                    "Sepolia Testnet Preview — Mainnet Compile-Locked Off",
                ),
                SECURITY_DISCLOSURE.into(),
            )),
            metrics,
            "seal-core-group",
            rows,
            cx,
        );
        col()
            .gap_3()
            .child(self.mount_runtime_packs_lifecycle_hook(cx))
            .child(mount)
            .child(tabs)
            .child(body)
    }
}
