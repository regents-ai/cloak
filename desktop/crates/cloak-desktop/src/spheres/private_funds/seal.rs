//! Cross-platform GPUI SEAL Sepolia Private Rail (`Polylog-Labs/seal-mono-repo`).
//!
//! Discovers verified `anon_funds_seal` pack or pinned binary, seals Sepolia signer in
//! `SecretStore` behind OS Owner Presence, executes confined `seal-cli` with 750 MiB
//! `MemoryGovernor` lease, verifies 0600 encrypted backups, and wipes secrets on teardown.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cloak_core::app_platform::OwnerOnlyJournal;
use cloak_core::models::detect_system_memory_gib;
use cloak_core::seal::{
    BACKUP_WARNING, PROVER_MIN_HEADROOM_BYTES, SEAL_MAINNET_AUDITED, SECURITY_DISCLOSURE,
    SEPOLIA_CHAIN_ID, SEPOLIA_DEFAULT_RPC_URL, SEPOLIA_POOL, SEPOLIA_RFQ_ADAPTER, SealAction,
    SealAddressSummary, SealBackupReceipt, SealBalanceSnapshot, SealPositionSpec,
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
use cloak_desktop_service::{
    DesktopService, ServiceSnapshot,
    domains::wallet_review::{
        custody_bridge::probe_private_funds_tor_socks, private_funds_policy::SealBackupGate,
    },
};
use cloak_ui_kit::{
    Btn, CopySecretButton, FormPageBuilder, Format, MetricItem, NoticeTone, Row, SectionTabs,
    UiSurface, WindowStore,
};
use gpui_kit::component::{button::Button, input::InputState};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wallet_clear_sign_core::{U256, format_exact_decimal};

use crate::runtime_packs::{PackPolicy, RuntimePacksGlobal, find_spec, pack_action_view};
use crate::spheres::shared_integration::{readout_row, wipe_opt_secret, wipe_secret_string};
use crate::workspace::WorkspaceWindow;

use super::models::mask_if_shielded;
use super::rail_panels::{RailPanel, funds_session_open};
use super::state::{
    InputBinder, PrivateFundsUiState, copy_owned_secret_to_clipboard, ensure_rail_inputs,
    parse_nonzero_evm_addr, parse_positive_decimal_units, replace_secret, sync_input_pairs,
    update_window_state, with_window_state,
};

const QUOTE_TTL: Duration = Duration::from_secs(120);
const SEAL_PACK_ID: &str = "anon_funds_seal";
const S_AMT: usize = 0;
const S_RECIP: usize = 1;
const S_PIN: usize = 2;
const S_WORDS: usize = 3;

const SEAL_SPECS: [(&str, usize, bool); 4] = [
    ("Exact amount (e.g. 0.05 or 25.00)…", 48, false),
    (
        "SEAL_… (1,758 letters) or 0x… Sepolia address…",
        1_820,
        false,
    ),
    ("64-hex SHA-256 pin for local seal binary…", 80, false),
    (
        "24 recovery words (for restore only — wiped on lock)…",
        512,
        true,
    ),
];

const SEAL_TABS: &[(SealTab, &str)] = &[
    (SealTab::Overview, "Overview"),
    (SealTab::DepositEarn, "Deposit & Earn"),
    (SealTab::SendSwap, "Send & Swap"),
    (SealTab::Backup, "Backup & Recovery"),
];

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
        k: SealQuoteKind,
        p: &str,
        d: Option<&str>,
        a: &str,
        r: Option<&str>,
    ) -> bool {
        self.kind == k
            && self.position_id.eq_ignore_ascii_case(p)
            && self.dest_position_id.as_deref() == d
            && self.amount_atomic == a
            && self.recipient_lower.as_deref() == r
            && self.created_at.elapsed() < QUOTE_TTL
    }

    fn extract(
        kind: SealQuoteKind,
        ids: (&str, Option<&str>, &str, Option<&str>),
        out_pos: &SealPositionSpec,
        data: &Value,
        keys: (&str, &str),
    ) -> Option<(Self, String)> {
        let q = Self {
            kind,
            position_id: ids.0.to_owned(),
            dest_position_id: ids.1.map(str::to_owned),
            amount_atomic: ids.2.to_owned(),
            recipient_lower: ids.3.map(str::to_ascii_lowercase),
            quoted_out_atomic: review_str(data, keys.0)?,
            min_out_atomic: review_str(data, keys.1)?,
            out_decimals: out_pos.decimals,
            out_symbol: out_pos.symbol.clone(),
            created_at: Instant::now(),
        };
        let (qv, mv) = (
            fmt_at(&q.quoted_out_atomic, out_pos.decimals),
            fmt_at(&q.min_out_atomic, out_pos.decimals),
        );
        let msg = match kind {
            SealQuoteKind::Deposit => {
                format!("Deposit quote ready: {qv} → min {mv} shares (valid 120s).")
            }
            SealQuoteKind::Convert => format!(
                "Conversion quote ready: {qv} → min {mv} {} shares (valid 120s).",
                pos_lbl(out_pos)
            ),
            SealQuoteKind::Withdraw => format!(
                "Withdrawal quote ready: {qv} {} (min {mv}, valid 120s).",
                out_pos.symbol
            ),
        };
        Some((q, msg))
    }
}

fn set_s<const I: usize>(s: &mut PrivateFundsUiState, v: String) {
    match I {
        S_AMT if s.seal.drafts[S_AMT] != v => {
            s.seal.drafts[S_AMT] = v;
            s.seal.invalidate_staged();
        }
        S_RECIP if s.seal.drafts[S_RECIP] != v => {
            let t = v.trim();
            s.seal.recipient_validation = (t.starts_with("SEAL_") || t.len() > 64)
                .then(|| validate_seal_address(t).map_err(|e| e.message));
            s.seal.drafts[S_RECIP] = v;
            s.seal.invalidate_staged();
        }
        S_PIN => s.seal.drafts[S_PIN] = v,
        S_WORDS => replace_secret(&mut s.seal.drafts[S_WORDS], v, 512),
        _ => {}
    }
}

const SEAL_SETTERS: [fn(&mut PrivateFundsUiState, String); 4] =
    [set_s::<0>, set_s::<1>, set_s::<2>, set_s::<3>];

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
    drafts: [String; 4],
    inputs: Option<[Entity<InputState>; 4]>,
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
        wipe_secret_string(&mut self.drafts[S_WORDS]);
    }

    pub(super) fn cancel_in_flight(&mut self) {
        (self.active_job, self.active_is_network) = (None, false);
    }

    pub(super) fn cancel_network_only(&mut self) {
        let _ = cancel_active_executions(true);
        self.invalidate_staged();
        if self.active_is_network {
            self.cancel_in_flight();
        }
    }

    pub(super) fn teardown(&mut self, hard: bool) {
        let _ = cancel_active_executions(!hard);
        self.cancel_in_flight();
        self.clear_secrets();
        self.invalidate_staged();
        self.last_rfq_precommitment = None;
        self.last_payment_file = None;
        self.pending_sync_inputs = true;
        if hard {
            (self.disk_load_started, self.balances, self.own_seal_address) = (false, None, None);
            (self.signer, self.resolved_binary) = (None, None);
            (self.binary_note, self.recipient_validation) = (None, None);
            self.drafts[S_AMT].clear();
            self.drafts[S_RECIP].clear();
        }
    }

    fn invalidate_staged(&mut self) {
        (self.quote, self.last_dry_run_summary) = (None, None);
    }

    fn create_inputs(&mut self, mut b: InputBinder<'_, '_>) -> Vec<Subscription> {
        self.inputs = Some(std::array::from_fn(|i| {
            let (ph, cap, secret) = SEAL_SPECS[i];
            b.field(ph, &self.drafts[i], cap, secret, SEAL_SETTERS[i])
        }));
        b.finish()
    }
}

fn ensure_seal_inputs(w: &mut Window, cx: &mut Context<WorkspaceWindow>, wid: &str) {
    ensure_rail_inputs(w, cx, wid, |st, b| {
        st.seal.inputs.is_none().then(|| st.seal.create_inputs(b))
    });
}

fn sync_seal_inputs(w: &mut Window, cx: &mut Context<WorkspaceWindow>, wid: &str) {
    let pairs = with_window_state(cx, wid, |s| {
        s.seal.pending_sync_inputs = false;
        let ins = s.seal.inputs.as_ref()?;
        let out = std::array::from_fn::<_, 4, _>(|i| (ins[i].clone(), s.seal.drafts[i].clone()));
        Some(out)
    });
    sync_input_pairs(w, cx, pairs.into_iter().flatten());
}

fn work_dir(dir: &Path) -> PathBuf {
    dir.join("seal-sepolia")
}
fn disk_journal(dir: &Path) -> OwnerOnlyJournal<SealRailDiskState> {
    OwnerOnlyJournal::new(work_dir(dir).join("rail-state.json"))
}
fn strip_sha(raw: &str) -> &str {
    let t = raw.trim();
    t.strip_prefix("sha256:").unwrap_or(t)
}
fn host_ram() -> u64 {
    detect_system_memory_gib()
        .unwrap_or(16)
        .saturating_mul(1_073_741_824)
}
fn dep_id() -> String {
    registry_snapshot_with_reserved(host_ram(), 0)
        .pins
        .deployment_id
}
fn load_disk(dir: &Path) -> SealRailDiskState {
    disk_journal(dir).load_read_only().unwrap_or_default()
}
fn fmt_at(raw: &str, dec: u8) -> String {
    U256::from_canonical_dec_str(raw.trim())
        .map_or_else(|_| raw.to_owned(), |u| format_exact_decimal(u, dec, true))
}
fn pos_lbl(p: &SealPositionSpec) -> String {
    format!(
        "{} {}",
        p.symbol,
        Format::pick(p.mode == "aave", "Aave", "Cash")
    )
}
fn review_str(d: &Value, k: &str) -> Option<String> {
    let v = d
        .get("review")
        .and_then(|r| r.get(k))
        .or_else(|| d.get(k))?;
    v.as_str().map(str::to_owned)
}
fn payment_addr(d: &Value) -> Option<String> {
    let v = d
        .get("paymentAddress")
        .or_else(|| d.get("account")?.get("paymentAddress"))?;
    let s = v.as_str()?.trim();
    s.starts_with("SEAL_").then(|| s.to_owned())
}
fn set_some<T>(dst: &mut Option<T>, src: Option<T>) {
    if src.is_some() {
        *dst = src;
    }
}
fn need_path(p: Option<&PathBuf>, msg: &'static str) -> Result<String, String> {
    Ok(p.ok_or(msg)?.to_string_lossy().into_owned())
}

fn mutate_disk(
    dir: &Path,
    f: impl FnOnce(&mut SealRailDiskState),
) -> Result<SealRailDiskState, String> {
    let _ = prepare_owner_only_dir(&work_dir(dir)).map_err(|e| e.message)?;
    let step = |st: &mut SealRailDiskState| {
        st.schema_version = 1;
        f(st);
        Ok((true, ()))
    };
    let on_sym = |e| format!("Refused symlink SEAL state file: {e}");
    let on_io = |e| format!("Cannot save SEAL state: {e}");
    disk_journal(dir)
        .mutate_typed(step, on_sym, on_io)
        .map(|(u, ())| u)
}

fn backup_gate_for(disk: &SealRailDiskState, dep: &str) -> SealBackupGate {
    let Some(b) = disk.backups_by_deployment.get(dep) else {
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

type ResolvedBin = (SealVerifiedBinary, SealBinarySource);

fn verify_bin(path: &str, sha: &str, src: SealBinarySource) -> Result<Option<ResolvedBin>, String> {
    Ok(Some((
        verify_pinned_binary(path, sha).map_err(|e| e.message)?,
        src,
    )))
}

fn resolve_binary(dir: &Path, disk: &SealRailDiskState) -> Result<Option<ResolvedBin>, String> {
    let win = cloak_platform::PlatformCapabilities::current().is_windows();
    let name = Format::pick(win, "seal.exe", "seal");
    if let Some(mp) = std::env::current_exe()
        .ok()
        .and_then(|e| locate_bundled_manifest(Some(&e)))
    {
        for sub in ["runtime-packs/anon_funds_seal", "packs/anon_funds_seal"] {
            let c = dir.join(sub).join(name);
            let ok = std::fs::symlink_metadata(&c)
                .is_ok_and(|m| !m.file_type().is_symlink() && m.is_file() && m.len() > 0);
            if ok && verify_sidecar_against_manifest(&c, &mp).is_ok() {
                let sha = sha256_file_hex(&c)
                    .map_err(|e| format!("Could not hash {SEAL_PACK_ID} binary: {e}"))?;
                return verify_bin(&c.to_string_lossy(), &sha, SealBinarySource::RuntimePack);
            }
        }
    }
    fn trim_opt(o: &Option<String>) -> Option<&str> {
        o.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }
    if let (Some(p), Some(sha)) = (trim_opt(&disk.binary_path), trim_opt(&disk.binary_sha256)) {
        return verify_bin(p, sha, SealBinarySource::LocalPin);
    }
    if let Some(env_bin) = env_override_binary("CLOAK_SEAL_BIN") {
        let raw = std::env::var("CLOAK_SEAL_BIN_SHA256").unwrap_or_default();
        let clean = strip_sha(&raw);
        if clean.is_empty() {
            let e = "CLOAK_SEAL_BIN is set, but CLOAK_SEAL_BIN_SHA256 is missing a 64-hex pin.";
            return Err(e.into());
        }
        return verify_bin(&env_bin.to_string_lossy(), clean, SealBinarySource::DevEnv);
    }
    Ok(None)
}

fn need_binary(dir: &Path) -> Result<SealVerifiedBinary, String> {
    let e = "Install the signed anon_funds_seal pack or pin a verified local seal binary first.";
    resolve_binary(dir, &load_disk(dir))?
        .map(|(b, _)| b)
        .ok_or_else(|| e.into())
}

fn seal_fence(
    svc: &DesktopService,
    (sgen, epoch, is_net): (u64, u64, bool),
) -> Option<ServiceSnapshot> {
    svc.snapshot().ok().filter(|s| {
        !s.locked
            && (s.service_generation, s.policy_epoch) == (sgen, epoch)
            && (!is_net || (funds_session_open(s) && s.tor_available))
    })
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
    PickAndPinBinary(String),
    ProvisionSigner,
    SyncBalances,
    AccountNew,
    AccountImportWords(String),
    AccountImportBackup,
    ExportBackup,
    VerifyBackupFile,
    Deposit(SealPositionSpec, String, Option<String>),
    Convert(SealPositionSpec, SealPositionSpec, String, Option<String>),
    Withdraw(SealPositionSpec, String, Option<String>, Option<String>),
    Consolidate(SealPositionSpec, bool),
    Send(SealPositionSpec, String, String, bool, bool),
    ImportPayment,
    SettlePayment(String, bool),
    RfqPrecommitment(SealPositionSpec),
}

impl SealJob {
    fn meta(&self) -> (&'static str, bool, bool) {
        let is_net = !matches!(
            self,
            Self::LoadDisk
                | Self::PickAndPinBinary(_)
                | Self::ProvisionSigner
                | Self::ExportBackup
                | Self::VerifyBackupFile
        );
        let prover = matches!(
            self,
            Self::Deposit(_, _, Some(_))
                | Self::Convert(_, _, _, Some(_))
                | Self::Withdraw(_, _, _, Some(_))
                | Self::Consolidate(_, true)
                | Self::Send(_, _, _, _, true)
                | Self::SettlePayment(_, _)
        );
        let p = Format::pick;
        let lbl = match self {
            Self::LoadDisk => "Checking SEAL state…",
            Self::PickAndPinBinary(_) => "Pinning local SEAL binary…",
            Self::ProvisionSigner => "Creating Sepolia signer…",
            Self::SyncBalances => "Syncing Sepolia balances…",
            Self::AccountNew => "Creating SEAL account…",
            Self::AccountImportWords(_) => "Restoring from 24 words…",
            Self::AccountImportBackup => "Importing encrypted backup…",
            Self::ExportBackup => "Exporting 0600 backup…",
            Self::VerifyBackupFile => "Verifying backup file…",
            Self::Deposit(_, _, m) => p(
                m.is_some(),
                "Executing deposit…",
                "Quoting Sepolia deposit…",
            ),
            Self::Convert(_, _, _, m) => {
                p(m.is_some(), "Proving conversion…", "Quoting Cash ↔ Aave…")
            }
            Self::Withdraw(_, _, _, m) => {
                p(m.is_some(), "Proving withdrawal…", "Quoting withdrawal…")
            }
            Self::Consolidate(_, ex) => p(*ex, "Consolidating notes…", "Planning consolidation…"),
            Self::Send(_, _, _, _, ex) => {
                p(*ex, "Proving private payment…", "Checking private send…")
            }
            Self::ImportPayment => "Importing payment file…",
            Self::SettlePayment(_, c) => p(*c, "Claiming payment…", "Reclaiming payment…"),
            Self::RfqPrecommitment(_) => "Generating RFQ precommitment…",
        };
        (lbl, is_net, prover)
    }

    fn presence_prompt(&self) -> Option<String> {
        Some(match self {
            Self::ProvisionSigner => "Create a dedicated SEAL Sepolia signer key in Cloak.".into(),
            Self::AccountNew => "Create a new SEAL Sepolia account (24 recovery words).".into(),
            Self::AccountImportWords(_) => "Restore SEAL Sepolia account from 24 words.".into(),
            Self::AccountImportBackup => {
                "Import encrypted SEAL backup into your Sepolia wallet.".into()
            }
            Self::ExportBackup => "Export encrypted 0600 SEAL Sepolia backup file.".into(),
            Self::Deposit(p, _, Some(_)) => {
                format!("Execute public Sepolia deposit into {}.", pos_lbl(p))
            }
            Self::Convert(s, d, _, Some(_)) => {
                format!(
                    "Prove and execute SEAL {} → {} conversion.",
                    pos_lbl(s),
                    pos_lbl(d)
                )
            }
            Self::Withdraw(p, _, _, Some(_)) => {
                format!("Prove and execute public withdrawal from {}.", pos_lbl(p))
            }
            Self::Consolidate(p, true) => {
                format!("Prove and consolidate SEAL notes in {}.", pos_lbl(p))
            }
            Self::Send(p, _, _, d, true) => {
                let m = Format::pick(*d, "final direct", "7-day reclaimable");
                format!("Prove and send {m} SEAL payment in {}.", pos_lbl(p))
            }
            Self::ImportPayment => {
                "Import a private SEAL payment file into your Sepolia wallet.".into()
            }
            Self::SettlePayment(_, true) => {
                "Prove and claim incoming SEAL payment on Sepolia.".into()
            }
            Self::SettlePayment(_, false) => {
                "Prove and reclaim expired SEAL payment on Sepolia.".into()
            }
            Self::RfqPrecommitment(p) => {
                format!("Generate SEAL RFQ precommitment for {}.", pos_lbl(p))
            }
            _ => return None,
        })
    }

    fn marks_stale(&self) -> bool {
        self.meta().2
            || matches!(
                self,
                Self::AccountNew | Self::ImportPayment | Self::RfqPrecommitment(_)
            )
    }

    fn to_action(
        &self,
        open: Option<&PathBuf>,
        save: Option<&PathBuf>,
    ) -> Result<(SealAction, Option<String>, Option<String>), String> {
        let (mut bkp, mut words) = (None, None);
        let act = match self {
            Self::SyncBalances => SealAction::Balance,
            Self::AccountNew => SealAction::AccountNew {
                words_out: String::new(),
            },
            Self::AccountImportWords(w) => {
                words = Some(w.clone());
                SealAction::AccountImportWords {
                    words_file: String::new(),
                }
            }
            Self::AccountImportBackup => {
                let input_path = need_path(open, "Select a SEAL backup file.")?;
                SealAction::AccountImportBackup { input_path }
            }
            Self::ExportBackup => {
                bkp = Some(need_path(
                    save,
                    "Choose a destination for the 0600 SEAL backup.",
                )?);
                SealAction::AccountExport {
                    output_path: String::new(),
                }
            }
            Self::Deposit(p, a, m) => SealAction::Deposit {
                position: p.id.clone(),
                amount_atomic: a.clone(),
                min_shares: m.clone(),
                execute: m.is_some(),
            },
            Self::Convert(s, d, sh, m) => SealAction::Convert {
                source: s.id.clone(),
                destination: d.id.clone(),
                shares: sh.clone(),
                min_shares: m.clone(),
                execute: m.is_some(),
            },
            Self::Withdraw(p, sh, r, m) => SealAction::Withdraw {
                position: p.id.clone(),
                shares: sh.clone(),
                recipient_evm: r.clone(),
                min_assets: m.clone(),
                execute: m.is_some(),
            },
            Self::Consolidate(p, ex) => SealAction::Consolidate {
                position: p.id.clone(),
                execute: *ex,
            },
            Self::Send(p, sh, r, d, ex) => SealAction::PaymentSend {
                position: p.id.clone(),
                shares: sh.clone(),
                recipient_seal: r.clone(),
                output_path: String::new(),
                direct_final: *d,
                execute: *ex,
            },
            Self::ImportPayment => {
                let input_path = need_path(open, "Select a SEAL payment file.")?;
                SealAction::PaymentImport { input_path }
            }
            Self::SettlePayment(c, true) => SealAction::PaymentClaim {
                commitment: c.clone(),
                execute: true,
            },
            Self::SettlePayment(c, false) => SealAction::PaymentReclaim {
                commitment: c.clone(),
                execute: true,
            },
            Self::RfqPrecommitment(p) => SealAction::RfqPrecommitment {
                position: p.id.clone(),
            },
            _ => unreachable!(),
        };
        Ok((act, bkp, words))
    }
}

#[derive(Default)]
struct SealJobOutcome {
    disk: Option<SealRailDiskState>,
    binary: Option<ResolvedBin>,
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

fn mark_stale(dir: &Path, dep: &str, reason: &str) -> Option<SealRailDiskState> {
    mutate_disk(dir, |st| {
        if let Some(e) = st.backups_by_deployment.get_mut(dep) {
            e.stale_reason = Some(reason.to_owned());
        }
    })
    .ok()
}

fn record_backup(
    dir: &Path,
    dep: &str,
    rec: &SealBackupReceipt,
    sha: &str,
) -> Result<SealRailDiskState, String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let entry = SealDeploymentBackup {
        path: rec.path.clone(),
        sha256_hex: rec.sha256_hex.clone(),
        mode_octal: rec.mode_octal.clone(),
        verified_by_binary_sha256: sha.to_owned(),
        verified_at_unix: ts,
        stale_reason: None,
    };
    mutate_disk(dir, |st| {
        st.backups_by_deployment.insert(dep.to_owned(), entry);
    })
}

fn build_exec_outcome(
    job: &SealJob,
    res: SealExecuteResult,
    disk: Option<SealRailDiskState>,
) -> SealJobOutcome {
    let mut out = SealJobOutcome {
        disk,
        balances: res.balances,
        own_seal_address: payment_addr(&res.data),
        recovery_words: res.recovery_words,
        payment_file: res.payment_file_path,
        clear_words_draft: matches!(job, SealJob::AccountImportWords(_)),
        ..Default::default()
    };
    let q_res = match job {
        SealJob::Deposit(p, a, None) => SealBoundQuote::extract(
            SealQuoteKind::Deposit,
            (&p.id, None, a, None),
            p,
            &res.data,
            ("shares", "minShares"),
        ),
        SealJob::Convert(s, d, sh, None) => {
            let ids = (&s.id as &str, Some(d.id.as_str()), sh.as_str(), None);
            SealBoundQuote::extract(
                SealQuoteKind::Convert,
                ids,
                d,
                &res.data,
                ("destinationShares", "minShares"),
            )
        }
        SealJob::Withdraw(p, sh, r, None) => {
            let ids = (&p.id as &str, None, sh.as_str(), r.as_deref());
            SealBoundQuote::extract(
                SealQuoteKind::Withdraw,
                ids,
                p,
                &res.data,
                ("assets", "minAssets"),
            )
        }
        _ => None,
    };
    if let Some((q, msg)) = q_res {
        (out.quote, out.status_msg) = (Some(q), Some(msg));
        return out;
    }
    let tx = res.data.get("txHash").and_then(Value::as_str);
    let msg: Option<String> = match job {
        SealJob::SyncBalances => Some("Synced SEAL Sepolia balances and pending payments over Tor.".into()),
        SealJob::AccountNew => {
            Some("Created SEAL Sepolia account. Copy your 24 recovery words now and export a 0600 backup.".into())
        }
        SealJob::AccountImportWords(_) => Some(
            "Restored SEAL account from 24 words. Import your encrypted backup to restore memos and RFQ legs."
                .into(),
        ),
        SealJob::AccountImportBackup => {
            let empty = res.data.get("imported").and_then(Value::as_bool) == Some(false);
            let a = "Backup opened, but contained no records for this Sepolia deployment (imported: false).";
            let b = "Imported encrypted SEAL backup records into your Sepolia wallet.";
            Some(Format::pick(empty, a, b).into())
        }
        SealJob::ExportBackup => res.backup_receipt.map(|rec| {
            let h = &rec.sha256_hex[..12.min(rec.sha256_hex.len())];
            format!("Exported and verified 0600 backup ({} bytes, sha256:{h}…).", rec.bytes)
        }),
        SealJob::Consolidate(p, false) => {
            let n = res.data.pointer("/review/notes").and_then(Value::as_u64).unwrap_or(0);
            let sh = fmt_at(&review_str(&res.data, "shares").unwrap_or_default(), p.decimals);
            let s = format!("Consolidate dry-run: {n} notes ({sh} {}) ready in {}.", p.symbol, pos_lbl(p));
            out.dry_run_summary = Some(s.clone());
            Some(s)
        }
        SealJob::Send(p, _, _, d, false) => {
            let sh = fmt_at(&review_str(&res.data, "shares").unwrap_or_default(), p.decimals);
            let mode = Format::pick(*d, "final direct", "7-day reclaimable");
            let s = format!("Dry-run OK: {sh} {} ({}, {mode}). No transaction broadcast.", p.symbol, pos_lbl(p));
            out.dry_run_summary = Some(s.clone());
            Some(s)
        }
        SealJob::RfqPrecommitment(p) => {
            let pre = res.data.get("precommitmentHex").or_else(|| res.data.get("precommitment"));
            out.rfq_precommitment = pre.and_then(Value::as_str).map(str::to_owned);
            Some(format!("Created RFQ receiving precommitment for {}. Export an updated 0600 backup.", pos_lbl(p)))
        }
        SealJob::ImportPayment => Some("Imported private SEAL payment file and synced balances.".into()),
        _ if job.meta().2 => {
            let sfx = tx.map_or_else(String::new, |h| format!(" (tx {})", Format::middle_truncate(h, 18)));
            Some(format!("SEAL Sepolia transaction confirmed{sfx}. Export an updated 0600 backup."))
        }
        _ => None,
    };
    out.status_msg = msg;
    out
}

async fn execute_seal_job(
    svc: DesktopService,
    job: SealJob,
    fence_key: (u64, u64, bool),
    picked_new: Option<PathBuf>,
    picked_open: Option<PathBuf>,
) -> Result<Option<SealJobOutcome>, String> {
    let (dir, dep, (_, is_net, needs_lease)) = (svc.data_dir(), dep_id(), job.meta());
    let wdir = work_dir(&dir);
    let live = seal_fence(&svc, fence_key)
        .ok_or("Session or Tor policy changed; SEAL action cancelled.")?;
    if let Some(prompt) = job.presence_prompt() {
        svc.confirm_seal_action(prompt, fence_key.0).await?;
        seal_fence(&svc, fence_key).ok_or("Session changed after owner confirmation.")?;
    }
    match &job {
        SealJob::LoadDisk => {
            let disk = load_disk(&dir);
            let signer = seal_signer_status(&dir, &wdir).ok();
            let (binary, binary_note) = match resolve_binary(&dir, &disk) {
                Ok(b) => (b, None),
                Err(e) => (None, Some(e)),
            };
            let out = SealJobOutcome {
                disk: Some(disk),
                binary,
                binary_note,
                signer,
                ..Default::default()
            };
            return Ok(Some(out));
        }
        SealJob::PickAndPinBinary(exp_sha) => {
            let path = need_path(picked_open.as_ref(), "Select a local seal binary.")?;
            let sha = strip_sha(exp_sha).to_ascii_lowercase();
            let v = verify_pinned_binary(&path, &sha).map_err(|e| e.message)?;
            let disk = mutate_disk(&dir, |st| {
                st.binary_path = Some(v.executable_path.clone());
                st.binary_sha256 = Some(v.sha256_hex.clone());
            })?;
            let msg = format!(
                "Pinned verified SEAL binary (sha256:{}…).",
                &v.sha256_hex[..12]
            );
            let binary = Some((v, SealBinarySource::LocalPin));
            return Ok(Some(SealJobOutcome {
                disk: Some(disk),
                status_msg: Some(msg),
                binary,
                ..Default::default()
            }));
        }
        SealJob::ProvisionSigner => {
            let status = provision_seal_signer(&dir, &wdir).map_err(|e| e.message)?;
            let addr = status.address.clone().unwrap_or_default();
            let msg = format!(
                "Created dedicated SEAL Sepolia signer {addr}. Fund with Sepolia ETH/tokens to deposit."
            );
            return Ok(Some(SealJobOutcome {
                signer: Some(status),
                status_msg: Some(msg),
                ..Default::default()
            }));
        }
        SealJob::VerifyBackupFile => {
            let path = need_path(picked_open.as_ref(), "Select an encrypted SEAL backup.")?;
            let bin = need_binary(&dir)?;
            let rec = verify_backup_file(&path).map_err(|e| e.message)?;
            if !u32::from_str_radix(&rec.mode_octal, 8).is_ok_and(|m| (m & 0o077) == 0) {
                let m = &rec.mode_octal;
                return Err(format!(
                    "Refused backup (mode {m}): owner-only 0600 permissions required."
                ));
            }
            let disk = record_backup(&dir, &dep, &rec, &bin.sha256_hex)?;
            let h = &rec.sha256_hex[..12.min(rec.sha256_hex.len())];
            let msg = format!(
                "Verified encrypted 0600 SEAL backup ({} bytes, sha256:{h}…).",
                rec.bytes
            );
            return Ok(Some(SealJobOutcome {
                disk: Some(disk),
                status_msg: Some(msg),
                ..Default::default()
            }));
        }
        _ => {}
    }
    let bin = need_binary(&dir)?;
    let Some((_, key)) = load_seal_signer_key(&dir, &wdir).map_err(|e| e.message)? else {
        return Err("Create a dedicated SEAL Sepolia signer in Overview first.".into());
    };
    let tor_proxy = is_net
        .then(|| {
            let e = "Cloak's isolated Tor SOCKS transport is not reachable.";
            probe_private_funds_tor_socks(&dir).ok_or(e)
        })
        .transpose()?;
    let _guard = if needs_lease {
        let l = svc
            .acquire_prover_lease("seal-prover", PROVER_MIN_HEADROOM_BYTES)
            .map_err(|e| e.to_string())?;
        Some(ProverLeaseGuard {
            svc: svc.clone(),
            lease_id: l.lease_id,
        })
    } else {
        None
    };
    let own_res = if _guard.is_some() {
        PROVER_MIN_HEADROOM_BYTES
    } else {
        0
    };
    let reserved = svc.prover_reserved_bytes().saturating_sub(own_res);
    let (action, bkp_dest, words_opt) = job.to_action(picked_open.as_ref(), picked_new.as_ref())?;
    let mk_req = |action, recovery_words, backup_dest_path, touch_id_confirmed, timeout| {
        SealExecuteRequest {
            action,
            binary_path: bin.executable_path.clone(),
            expected_binary_sha256: bin.sha256_hex.clone(),
            work_dir: wdir.to_string_lossy().into_owned(),
            security_profile: live.security_profile,
            offline_session_enforced: live.offline_session_enforced,
            tor_socks_proxy: tor_proxy.clone(),
            rpc_url: SEPOLIA_DEFAULT_RPC_URL.into(),
            signer_key_hex: Some(key.as_str().to_owned()),
            recovery_words,
            backup_dest_path,
            touch_id_confirmed,
            host_ram_bytes: Some(host_ram()),
            active_governor_bytes: Some(reserved),
            timeout_secs: Some(timeout),
        }
    };
    let rt = svc.runtime_bridge().handle().clone();
    let timeout = if needs_lease { 180 } else { 90 };
    let req = mk_req(
        action,
        words_opt,
        bkp_dest,
        job.presence_prompt().is_some(),
        timeout,
    );
    let res = match rt
        .spawn(execute_confined(req))
        .await
        .map_err(|_| "SEAL worker task panicked.")?
    {
        Ok(r) => r,
        Err(e) => {
            if e.code == "seal_post_broadcast_error" {
                let r = "Post-broadcast interruption — export a fresh 0600 backup.";
                let _ = mark_stale(&dir, &dep, r);
            }
            return Err(e.message);
        }
    };
    let mut own_addr = payment_addr(&res.data);
    let need_addr = matches!(job, SealJob::SyncBalances) && own_addr.is_none();
    if need_addr && seal_fence(&svc, fence_key).is_some() {
        let addr_req = mk_req(SealAction::AccountAddress, None, None, false, 45);
        if let Ok(Ok(r)) = rt.spawn(execute_confined(addr_req)).await {
            own_addr = payment_addr(&r.data);
        }
    }
    let updated_disk = if let Some(ref rec) = res.backup_receipt {
        record_backup(&dir, &dep, rec, &bin.sha256_hex).ok()
    } else if res.broadcast_attempted || job.marks_stale() {
        mark_stale(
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
}

fn apply_seal_outcome(
    s: &mut PrivateFundsUiState,
    out: SealJobOutcome,
    is_load: bool,
    stale: bool,
) {
    if let Some(d) = out.disk {
        s.preview.seal_backup_gate = backup_gate_for(&d, &dep_id());
        s.seal.disk = d;
    }
    if out.binary.is_some() || is_load {
        (s.seal.resolved_binary, s.seal.binary_note) = (out.binary, out.binary_note);
    }
    set_some(&mut s.seal.signer, out.signer);
    set_some(&mut s.seal.balances, out.balances);
    set_some(&mut s.seal.own_seal_address, out.own_seal_address);
    if let Some(w) = out.recovery_words {
        wipe_opt_secret(&mut s.seal.one_time_recovery_words);
        s.seal.one_time_recovery_words = Some(w);
    }
    if out.quote.is_some() {
        s.seal.quote = out.quote;
    } else if stale {
        s.seal.quote = None;
    }
    set_some(&mut s.seal.last_dry_run_summary, out.dry_run_summary);
    set_some(&mut s.seal.last_payment_file, out.payment_file);
    set_some(&mut s.seal.last_rfq_precommitment, out.rfq_precommitment);
    if out.clear_words_draft {
        wipe_secret_string(&mut s.seal.drafts[S_WORDS]);
        s.seal.pending_sync_inputs = true;
    }
    if let Some(msg) = out.status_msg {
        s.set_status(msg);
    }
}

async fn recv_pick<T, E>(
    rx: impl Future<Output = Result<anyhow::Result<Option<T>>, E>>,
) -> Result<Option<T>, String> {
    rx.await.unwrap_or(Ok(None)).map_err(|e| e.to_string())
}

impl WorkspaceWindow {
    fn run_seal_job(&self, job: SealJob, cx: &mut Context<Self>) {
        let preview = self.service.is_fixture_mode() || self.is_any_break_ui_active(cx);
        if !matches!(job, SealJob::LoadDisk) && preview {
            let e = "Leave preview or fixture mode before running live SEAL actions.";
            return self.pf_update(cx, |s| s.set_error(e));
        }
        let Ok(snap0) = self.service.snapshot() else {
            return;
        };
        let (lbl, is_net, _) = job.meta();
        let fence_key = (snap0.service_generation, snap0.policy_epoch, is_net);
        if snap0.locked || (is_net && (!funds_session_open(&snap0) || !snap0.tor_available)) {
            let n = "Unlock Private Funds and connect Tor before running SEAL network actions.";
            let m = Format::pick(is_net, n, "Unlock Private Funds first.");
            return self.pf_update(cx, |s| s.set_error(m));
        }
        let (ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            if s.seal.active_job.is_some() {
                return (s.ui_generation, 0);
            }
            let seq = s.next_async_seq();
            s.seal.active_job = Some((seq, lbl));
            (s.seal.active_is_network, s.error_banner) = (is_net, None);
            (s.ui_generation, seq)
        });
        if seq == 0 {
            return;
        }
        cx.notify();

        let new_pk = matches!(job, SealJob::ExportBackup).then(|| {
            cx.prompt_for_new_path(&self.service.data_dir(), Some("seal-sepolia-backup.json"))
        });
        let open_pk = match job {
            SealJob::PickAndPinBinary(_) => Some("Select local seal binary"),
            SealJob::VerifyBackupFile => Some("Select encrypted SEAL backup"),
            SealJob::AccountImportBackup => Some("Import encrypted SEAL backup"),
            SealJob::ImportPayment => Some("Import SEAL payment file"),
            _ => None,
        }
        .map(|p| {
            let o = PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(p.into()),
            };
            cx.prompt_for_paths(o)
        });

        let (svc, is_load, stale) = (
            self.service.clone(),
            matches!(job, SealJob::LoadDisk),
            job.marks_stale(),
        );
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let p_new = match new_pk {
                        Some(rx) => match recv_pick(rx).await? {
                            Some(p) => Some(p),
                            None => return Ok(None),
                        },
                        None => None,
                    };
                    let p_open = match open_pk {
                        Some(rx) => match recv_pick(rx).await?.and_then(|v| v.into_iter().next()) {
                            Some(p) => Some(p),
                            None => return Ok(None),
                        },
                        None => None,
                    };
                    execute_seal_job(svc, job, fence_key, p_new, p_open).await
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let valid = seal_fence(&this.service, fence_key).is_some();
                this.pf_update(cx, |s| {
                    let cleared = s.seal.active_job.take_if(|(q, _)| *q == seq).is_some();
                    if cleared {
                        s.seal.active_is_network = false;
                    }
                    if !cleared || s.ui_generation != ui_gen || !valid {
                        return;
                    }
                    match result {
                        Ok(Some(out)) => apply_seal_outcome(s, out, is_load, stale),
                        Ok(None) => {}
                        Err(err) => {
                            let refreshed = load_disk(&this.service.data_dir());
                            s.preview.seal_backup_gate = backup_gate_for(&refreshed, &dep_id());
                            s.seal.disk = refreshed;
                            s.set_error(err);
                        }
                    }
                });
            });
        })
        .detach();
    }

    fn seal_btn(
        &self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        pri: bool,
        dis: bool,
        job: SealJob,
        cx: &Context<Self>,
    ) -> Button {
        let cb = cx.listener(move |t, _, _, cx| t.run_seal_job(job.clone(), cx));
        let k = if pri { Btn::Primary } else { Btn::Ghost };
        Btn::of(id, lbl, k, dis, cb)
    }

    fn seal_pair(
        &self,
        ttl: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        l: (&'static str, &'static str, bool, SealJob),
        r: (&'static str, &'static str, bool, SealJob),
        cx: &Context<Self>,
    ) -> AnyElement {
        let lb = self.seal_btn(l.0, l.1, false, l.2, l.3, cx);
        let rb = self.seal_btn(r.0, r.1, true, r.2, r.3, cx);
        Row::sub(ttl, sub, Btn::pair(lb, rb), cx)
    }

    fn seal_quote(
        &self,
        hdr: (String, &'static str),
        quote: Option<&SealBoundQuote>,
        q_sub: impl FnOnce(&SealBoundQuote) -> String,
        btns: (
            (&'static str, &'static str, bool),
            (&'static str, &'static str, bool),
        ),
        mk: impl Fn(Option<String>) -> SealJob,
        cx: &Context<Self>,
    ) -> AnyElement {
        let ((ttl, hint), (q_btn, e_btn)) = (hdr, btns);
        let sub = quote.map_or_else(|| hint.into(), q_sub);
        let min = Some(quote.map_or_else(String::new, |q| q.min_out_atomic.clone()));
        let l = (q_btn.0, q_btn.1, q_btn.2, mk(None));
        let r = (e_btn.0, e_btn.1, e_btn.2, mk(min));
        self.seal_pair(ttl, sub, l, r, cx)
    }

    fn seal_copy(
        &self,
        id: &'static str,
        lbl: &'static str,
        sec: String,
        locked: bool,
        cx: &Context<Self>,
    ) -> Button {
        let cb = cx.listener(move |t, _, _, cx| {
            copy_owned_secret_to_clipboard(cx, &t.window_id, &t.service, &sec)
        });
        CopySecretButton::ephemeral(id, lbl, false, locked, cb)
    }

    fn seal_idx_bar(
        &self,
        prefix: &'static str,
        labels: Vec<(usize, String)>,
        active: usize,
        apply: fn(&mut SealUiState, usize),
        cx: &Context<Self>,
    ) -> Div {
        let (wid, weak) = (self.window_id.clone(), cx.weak_entity());
        UiSurface::bar().children(labels.into_iter().map(|(idx, lbl)| {
            let (w, wk) = (wid.clone(), weak.clone());
            let on = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                update_window_state(cx, &w, |s| {
                    apply(&mut s.seal, idx);
                    s.seal.invalidate_staged();
                });
                let _ = wk.update(cx, |_, cx| cx.notify());
            };
            Btn::choice(format!("{prefix}-{idx}"), lbl, idx == active, on)
        }))
    }

    pub(super) fn panel_seal_view(&self, panel: RailPanel<'_>, cx: &mut Context<Self>) -> Div {
        use SealJob as J;
        let (st, sess) = (panel.state, panel.session);
        let (sl, locked, busy) = (&st.seal, sess.locked, st.seal.active_job.is_some());
        let live_ok = !self.service.is_fixture_mode() && !self.is_any_break_ui_active(cx);
        let net_ok = panel.policy.network_allowed && sess.tor_available && !locked;
        let h = st.privacy_shield_hidden || locked;
        let reg = registry_snapshot_with_reserved(host_ram(), self.service.prover_reserved_bytes());
        let positions = &reg.pins.positions;
        let pos = &positions[sl.selected_pos_idx.min(positions.len().saturating_sub(1))];
        let has_bin = sl.resolved_binary.is_some();
        let has_signer = sl.signer.as_ref().is_some_and(|s| s.configured);
        let ready_net = net_ok && live_ok && has_bin && has_signer && !busy;
        let ready_off = !locked && live_ok && has_bin && has_signer && !busy;
        let suf = reg.prover_memory.sufficient;
        let (mid, pick) = (Format::middle_truncate, Format::pick);

        let packs_hook = self
            .mount_runtime_packs_lifecycle_hook(cx)
            .into_any_element();
        let runtime_row = self.rail_runtime_status_row(st, cx);
        let pack_row = (sl.tab == SealTab::Overview)
            .then(|| {
                let pack = find_spec(SEAL_PACK_ID)?;
                let pol = PackPolicy::from_session(sess);
                let dir = self.service.data_dir();
                let snap = RuntimePacksGlobal::sync_and_snapshot(&self.window_id, &dir, pol, cx);
                let pv = pack_action_view(pack, snap.statuses.get(SEAL_PACK_ID)?, pol);
                let b =
                    Self::render_runtime_pack_action_btn(pack, &pv, "seal-pack", Btn::Ghost, cx);
                let ttl = "SEAL Runtime Pack (anon_funds_seal)";
                Some(Row::sub(ttl, pv.detail.clone(), b, cx))
            })
            .flatten();
        let own_qr_row = (sl.tab == SealTab::Overview)
            .then_some(sl.own_seal_address.as_deref())
            .flatten()
            .map(|own| {
                let ttl = "Your Private SEAL Receive Address (SEAL_…)";
                self.render_receive_qr_row("seal-own-address", ttl, own, panel, cx)
            });

        let tabs = SectionTabs::view_choices(
            "seal-tab",
            SEAL_TABS,
            sl.tab,
            |t, tab, cx| {
                t.pf_update(cx, |s| {
                    if s.seal.tab != tab {
                        s.seal.tab = tab;
                        s.seal.invalidate_staged();
                    }
                })
            },
            cx,
        );
        const MODES: &[(bool, &str)] = &[(false, "Reclaimable (7 days)"), (true, "Final Direct")];
        let send_mode_bar = (sl.tab == SealTab::SendSwap).then(|| {
            SectionTabs::view_choices(
                "seal-send-mode",
                MODES,
                sl.send_direct_final,
                |t, d, cx| {
                    t.pf_update(cx, |s| {
                        s.seal.send_direct_final = d;
                        s.seal.invalidate_staged();
                    })
                },
                cx,
            )
        });

        let cx: &Context<Self> = cx;
        let pri =
            |id: &str, l: &str, d, j| self.seal_btn(id.to_owned(), l.to_owned(), true, d, j, cx);
        let act =
            |id: &str, l: &str, d, j| self.seal_btn(id.to_owned(), l.to_owned(), false, d, j, cx);
        let wid = self.window_id.clone();
        let (need_sync, need_load, ws_weak) = (
            sl.pending_sync_inputs,
            !sl.disk_load_started && !locked && !busy,
            cx.weak_entity(),
        );
        let mount = WindowStore::mount_hook(move |window, cx| {
            let _ = ws_weak.update(cx, |this, cx| {
                ensure_seal_inputs(window, cx, &wid);
                if need_sync {
                    sync_seal_inputs(window, cx, &wid);
                }
                if need_load {
                    update_window_state(cx, &wid, |s| s.seal.disk_load_started = true);
                    this.run_seal_job(J::LoadDisk, cx);
                }
            });
        });
        let fstrip = |rows: &mut Vec<AnyElement>, items: &[(&'static str, f32, usize)]| {
            if let Some(ins) = &sl.inputs {
                let els = items.iter().map(|&(id, w, ix)| {
                    UiSurface::flex_input(id, w, &ins[ix], false).into_any_element()
                });
                rows.push(Row::field_strip(els));
            }
        };
        let bkp_m = match &st.preview.seal_backup_gate {
            SealBackupGate::VerifiedByBinary { .. } => "Verified (0600)",
            SealBackupGate::ExportedUnverified { .. } => "Export Fresh Backup",
            SealBackupGate::NotExported => "Not Exported",
        };
        let net_m = MetricItem::new("Network", format!("Sepolia ({SEPOLIA_CHAIN_ID})"))
            .subtitle(pick(SEAL_MAINNET_AUDITED, "Audited", "Mainnet locked off"))
            .primary();
        let ram_v = Format::bytes(reg.prover_memory.available_headroom_bytes);
        let ram_m = MetricItem::new("Prover RAM", ram_v).subtitle(pick(
            suf,
            "Need >= 750 MiB",
            "Pause local AI",
        ));
        let metrics = vec![
            net_m,
            ram_m,
            MetricItem::new("Backup Gate", bkp_m).subtitle("0600 archive"),
        ];

        let mut rows: Vec<AnyElement> = vec![runtime_row];
        if let Some((_, lbl)) = sl.active_job {
            let cancel = cx.listener(|t, _, _, cx| {
                let _ = cancel_work_dir_executions(&work_dir(&t.service.data_dir()), false);
                t.pf_update(cx, |s| {
                    s.seal.cancel_in_flight();
                    s.set_status("Stopped active SEAL worker.");
                });
            });
            let cb = Btn::of(
                "seal-cancel-worker",
                "Cancel Worker",
                Btn::Ghost,
                false,
                cancel,
            );
            rows.push(Row::sub("Active SEAL Worker", lbl, cb, cx));
        }

        match sl.tab {
            SealTab::Overview => {
                if let Some(pr) = pack_row {
                    rows.push(pr);
                }
                let bin_sub = match &sl.resolved_binary {
                    Some((v, src)) => {
                        let p = mid(&v.executable_path, 48);
                        format!("{} · sha256:{}… · {p}", src.label(), &v.sha256_hex[..12])
                    }
                    None => sl.binary_note.clone().unwrap_or_else(|| {
                        "No verified seal binary yet. Install anon_funds_seal above or enter a \
                         64-hex SHA-256 pin and pick a local binary."
                            .into()
                    }),
                };
                fstrip(&mut rows, &[("seal-pin-sha", 260., S_PIN)]);
                let pin_ok = strip_sha(&sl.drafts[S_PIN]).len() == 64;
                let rescan = act("seal-rescan-disk", "Rescan", locked || busy, J::LoadDisk);
                let pin_j = J::PickAndPinBinary(sl.drafts[S_PIN].clone());
                let p_dis = locked || busy || !live_ok || !pin_ok;
                let pick_b = act("seal-pick-bin", "Pick & Pin Local Binary…", p_dis, pin_j);
                let b_ttl = "Verified SEAL Worker Binary";
                rows.push(Row::selectable(
                    "seal-binary-row",
                    b_ttl,
                    bin_sub,
                    has_bin,
                    Btn::pair(rescan, pick_b),
                    cx,
                ));
                let conf = seal_confinement_summary();
                rows.push(Row::kv_sub(
                    "OS Process Confinement",
                    conf,
                    "Loopback RPC",
                    cx,
                ));
                let sg_sub = match &sl.signer {
                    Some(sg) if sg.configured => {
                        let a = mask_if_shielded(sg.address.as_deref().unwrap_or("—"), h);
                        format!(
                            "{a} · {} (fund with Sepolia ETH for gas/deposits)",
                            sg.backing.label
                        )
                    }
                    _ => "Dedicated Sepolia secp256k1 signer sealed in Cloak SecretStore.".into(),
                };
                let sg_btn = if has_signer {
                    let a = sl
                        .signer
                        .as_ref()
                        .and_then(|s| s.address.clone())
                        .unwrap_or_default();
                    self.seal_copy("seal-copy-signer", "Copy Signer", a, locked, cx)
                } else {
                    let d = locked || busy || !live_ok;
                    pri(
                        "seal-provision-signer",
                        "Create Sepolia Signer",
                        d,
                        J::ProvisionSigner,
                    )
                };
                let s_ttl = "Sepolia Signer Custody";
                rows.push(Row::selectable(
                    "seal-signer-row",
                    s_ttl,
                    sg_sub,
                    has_signer,
                    sg_btn,
                    cx,
                ));
                let c_ttl = format!(
                    "Pinned Sepolia Deployment ({} code hashes · {} positions)",
                    reg.pinned_code_hash_count,
                    positions.len()
                );
                let c_sub = format!("Pool {SEPOLIA_POOL}\nRFQ {SEPOLIA_RFQ_ADAPTER}");
                rows.push(readout_row("seal-contracts", c_ttl, c_sub, "Zero ASPs", cx));
                let sync_sub = sl.balances.as_ref().map_or_else(
                    || "Sync Sepolia balances, notes, and pending payments over Tor.".into(),
                    |b| {
                        let (bl, nc, rc, pc) = (
                            &b.block,
                            b.note_count,
                            b.reserved_note_count,
                            b.payments.len(),
                        );
                        format!("Block {bl} · {nc} notes ({rc} reserved) · {pc} payments")
                    },
                );
                let sb = pri(
                    "seal-sync",
                    "Sync Balances via Tor",
                    !ready_net,
                    J::SyncBalances,
                );
                rows.push(Row::sub("Shielded Wallet Sync", sync_sub, sb, cx));
                if let Some(qr) = own_qr_row {
                    rows.push(qr);
                }
                if let Some(ref snap) = sl.balances {
                    let groups = [
                        ("Private Cash", &snap.idle_balances),
                        ("Private Aave Earn", &snap.aave_earn_balances),
                    ];
                    for (label, list) in groups {
                        for (ix, r) in list
                            .iter()
                            .enumerate()
                            .filter(|(_, r)| r.shares != "0" || r.assets != "0")
                        {
                            let amt = mask_if_shielded(
                                &format!("{} {}", fmt_at(&r.assets, r.decimals), r.symbol),
                                h,
                            );
                            let sh = format!(
                                "Shares: {}",
                                mask_if_shielded(&fmt_at(&r.shares, r.decimals), h)
                            );
                            let id = format!("seal-bal-{label}-{ix}");
                            let ttl = format!("{} · {label}", r.symbol);
                            rows.push(readout_row(id, ttl, sh, amt, cx));
                        }
                    }
                    for (ix, pm) in snap.payments.iter().take(8).enumerate() {
                        let is_in = pm.direction.eq_ignore_ascii_case("incoming")
                            || pm.direction.eq_ignore_ascii_case("received");
                        let id = format!("seal-pm-act-{ix}");
                        let l = pick(is_in, "Claim", "Reclaim (7d+)");
                        let j = J::SettlePayment(pm.commitment.clone(), is_in);
                        let b = act(&id, l, !ready_net || !suf, j);
                        let ttl = format!("Pending Payment · {} ({})", pm.direction, pm.status);
                        let sub = format!(
                            "{} · shares {}",
                            mid(&pm.commitment, 22),
                            mask_if_shielded(&pm.shares, h)
                        );
                        rows.push(Row::sub(ttl, sub, b, cx));
                    }
                }
            }
            SealTab::DepositEarn => {
                let p_opts = positions
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (i, pos_lbl(p)))
                    .collect();
                let set_p: fn(&mut SealUiState, usize) = |sl, i| sl.selected_pos_idx = i;
                let p_bar = self.seal_idx_bar("seal-pos", p_opts, sl.selected_pos_idx, set_p, cx);
                let p_ttl = format!(
                    "Active Position ({} · {} decimals)",
                    pos_lbl(pos),
                    pos.decimals
                );
                rows.push(Row::sub(
                    p_ttl,
                    format!("Token {}", mid(&pos.token, 26)),
                    p_bar,
                    cx,
                ));
                fstrip(
                    &mut rows,
                    &[
                        ("seal-de-amt", 160., S_AMT),
                        ("seal-de-recip", 220., S_RECIP),
                    ],
                );
                let amt = parse_positive_decimal_units(&sl.drafts[S_AMT], pos.decimals)
                    .ok()
                    .map(|u| u.to_dec_string());
                let dep_q = amt.as_deref().and_then(|a| {
                    sl.quote
                        .as_ref()
                        .filter(|q| q.is_fresh(SealQuoteKind::Deposit, &pos.id, None, a, None))
                });
                let amt_s = amt.clone().unwrap_or_default();
                let dep_hint = "Deposits are public on Sepolia. Quote minShares before executing.";
                let dep_fmt = |q: &SealBoundQuote| {
                    let (a, b) = (
                        fmt_at(&q.quoted_out_atomic, q.out_decimals),
                        fmt_at(&q.min_out_atomic, q.out_decimals),
                    );
                    format!("Quote ready: {a} → min {b} shares (expires <120s).")
                };
                let dq = (
                    "seal-quote-dep",
                    "Quote Deposit",
                    !ready_net || amt.is_none(),
                );
                let de = (
                    "seal-exec-dep",
                    "Execute Deposit",
                    !ready_net || dep_q.is_none() || !suf,
                );
                let mk_dep = |m| J::Deposit(pos.clone(), amt_s.clone(), m);
                let d_ttl = format!("1. Public Deposit → {}", pos_lbl(pos));
                rows.push(self.seal_quote((d_ttl, dep_hint), dep_q, dep_fmt, (dq, de), mk_dep, cx));
                let pairs: Vec<(usize, usize)> = positions
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| {
                        let m = |d: &SealPositionSpec| {
                            d.token.eq_ignore_ascii_case(&s.token) && d.mode != s.mode
                        };
                        positions.iter().position(m).map(|j| (i, j))
                    })
                    .collect();
                if let Some(&(si, di)) =
                    pairs.get(sl.convert_pair_idx.min(pairs.len().saturating_sub(1)))
                {
                    let (src_p, dst_p) = (&positions[si], &positions[di]);
                    let copts = pairs
                        .iter()
                        .enumerate()
                        .map(|(pi, &(s, d))| {
                            let dm = pick(positions[d].mode == "aave", "Aave", "Cash");
                            (pi, format!("{} → {dm}", pos_lbl(&positions[s])))
                        })
                        .collect();
                    let set_c: fn(&mut SealUiState, usize) = |sl, i| sl.convert_pair_idx = i;
                    let cbar =
                        self.seal_idx_bar("seal-conv-pair", copts, sl.convert_pair_idx, set_c, cx);
                    let c_h = "2. Private Cash ↔ Aave Earn (Convertible Assets Only)";
                    let c_s = "WETH & WBTC have idle mode only and are excluded.";
                    rows.push(Row::sub(c_h, c_s, cbar, cx));
                    let c_amt = parse_positive_decimal_units(&sl.drafts[S_AMT], src_p.decimals)
                        .ok()
                        .map(|u| u.to_dec_string());
                    let c_q = c_amt.as_deref().and_then(|a| {
                        let k = SealQuoteKind::Convert;
                        sl.quote
                            .as_ref()
                            .filter(|q| q.is_fresh(k, &src_p.id, Some(&dst_p.id), a, None))
                    });
                    let c_s = c_amt.clone().unwrap_or_default();
                    let c_hint = "Quote destination shares before proving conversion.";
                    let c_fmt = |q: &SealBoundQuote| {
                        format!(
                            "Quote ready: min {} {} shares.",
                            fmt_at(&q.min_out_atomic, q.out_decimals),
                            q.out_symbol
                        )
                    };
                    let cq = (
                        "seal-quote-conv",
                        "Quote Convert",
                        !ready_net || c_amt.is_none(),
                    );
                    let ce = (
                        "seal-exec-conv",
                        "Execute Convert",
                        !ready_net || c_q.is_none() || !suf,
                    );
                    let mk_c = |m| J::Convert(src_p.clone(), dst_p.clone(), c_s.clone(), m);
                    let c_ttl = format!("Convert {} → {}", pos_lbl(src_p), pos_lbl(dst_p));
                    rows.push(self.seal_quote((c_ttl, c_hint), c_q, c_fmt, (cq, ce), mk_c, cx));
                }
                let wd_r = if sl.drafts[S_RECIP].trim().is_empty() {
                    Ok(None)
                } else {
                    parse_nonzero_evm_addr(&sl.drafts[S_RECIP]).map(Some)
                };
                let wd_low = wd_r
                    .as_ref()
                    .ok()
                    .and_then(|o| o.as_ref().map(|r| r.to_ascii_lowercase()));
                let wd_q = amt.as_deref().and_then(|a| {
                    let k = SealQuoteKind::Withdraw;
                    sl.quote
                        .as_ref()
                        .filter(|q| q.is_fresh(k, &pos.id, None, a, wd_low.as_deref()))
                });
                let wd_rec = wd_r.as_ref().ok().cloned().flatten();
                let w_hint = "Leave recipient blank to withdraw to your Sepolia signer, or enter a 0x address.";
                let w_fmt = |q: &SealBoundQuote| {
                    let (a, b) = (
                        fmt_at(&q.quoted_out_atomic, q.out_decimals),
                        fmt_at(&q.min_out_atomic, q.out_decimals),
                    );
                    format!("Quote ready: {a} {} (min {b}).", q.out_symbol)
                };
                let wq = (
                    "seal-quote-wd",
                    "Quote Withdraw",
                    !ready_net || amt.is_none() || wd_r.is_err(),
                );
                let we = (
                    "seal-exec-wd",
                    "Execute Withdraw",
                    !ready_net || wd_q.is_none() || !suf,
                );
                let mk_w = |m| J::Withdraw(pos.clone(), amt_s.clone(), wd_rec.clone(), m);
                let w_ttl = format!("3. Public Withdraw from {}", pos_lbl(pos));
                rows.push(self.seal_quote((w_ttl, w_hint), wd_q, w_fmt, (wq, we), mk_w, cx));
                let cons_sub = sl.last_dry_run_summary.clone().unwrap_or_else(|| {
                    "Merges up to 8 smaller notes into one spendable note.".into()
                });
                let c_l = (
                    "seal-plan-cons",
                    "Plan Consolidate",
                    !ready_net,
                    J::Consolidate(pos.clone(), false),
                );
                let c_r = (
                    "seal-exec-cons",
                    "Consolidate",
                    !ready_net || !suf,
                    J::Consolidate(pos.clone(), true),
                );
                let cn_ttl = format!("4. Consolidate Notes ({})", pos_lbl(pos));
                rows.push(self.seal_pair(cn_ttl, cons_sub, c_l, c_r, cx));
            }
            SealTab::SendSwap => {
                fstrip(
                    &mut rows,
                    &[
                        ("seal-send-amt", 160., S_AMT),
                        ("seal-send-recip", 260., S_RECIP),
                    ],
                );
                let val_sub = match &sl.recipient_validation {
                    Some(Ok(a)) => format!(
                        "Valid SPEC §4.13 address · {} (suite 0x{:02x})",
                        a.fingerprint, a.suite
                    ),
                    Some(Err(e)) => format!("Invalid SEAL address: {e}"),
                    None => format!(
                        "Active position: {} · Paste a 1,758-char SEAL_… recipient address.",
                        pos_lbl(pos)
                    ),
                };
                if let Some(m_bar) = send_mode_bar {
                    rows.push(Row::sub("Payment Mode & Address Check", val_sub, m_bar, cx));
                }
                let s_amt = parse_positive_decimal_units(&sl.drafts[S_AMT], pos.decimals)
                    .ok()
                    .map(|u| u.to_dec_string());
                let bad = !ready_net
                    || s_amt.is_none()
                    || !matches!(sl.recipient_validation, Some(Ok(_)));
                let (sh, rec) = (
                    s_amt.unwrap_or_default(),
                    sl.drafts[S_RECIP].trim().to_owned(),
                );
                let send_sub = sl.last_dry_run_summary.clone().unwrap_or_else(|| {
                    "Dry-run checks notes without broadcasting; Execute requires owner confirmation.".into()
                });
                let pj = J::Send(
                    pos.clone(),
                    sh.clone(),
                    rec.clone(),
                    sl.send_direct_final,
                    false,
                );
                let ej = J::Send(pos.clone(), sh, rec, sl.send_direct_final, true);
                let sl_b = ("seal-plan-send", "Dry-Run Plan", bad, pj);
                let sr_b = ("seal-exec-send", "Send Privately", bad || !suf, ej);
                rows.push(self.seal_pair(
                    format!("Private Send ({})", pos_lbl(pos)),
                    send_sub,
                    sl_b,
                    sr_b,
                    cx,
                ));
                if let Some(ref pf) = sl.last_payment_file {
                    let t = "Last Exported Payment File";
                    rows.push(readout_row(
                        "seal-last-payment-file",
                        t,
                        pf.clone(),
                        "0600 JSON",
                        cx,
                    ));
                }
                let imp_b = act(
                    "seal-import-payment",
                    "Import Payment File…",
                    !ready_net,
                    J::ImportPayment,
                );
                let imp_s = "Import a peer payment JSON file so it appears in your claimable payments list.";
                rows.push(Row::sub("Import Incoming Payment File", imp_s, imp_b, cx));
                let rfq_sub = sl.last_rfq_precommitment.clone().unwrap_or_else(|| {
                    "Generates a real receiving precommitment for hosted RFQ makers. Live hosted \
                     quote discovery is not exposed in seal-cli yet; makers see requested \
                     positions, amounts, and accepted taker legs."
                        .into()
                });
                let r_lbl = format!("Generate RFQ Precommitment ({})", pos.symbol);
                let r_btn = act(
                    "seal-rfq-pre",
                    &r_lbl,
                    !ready_net,
                    J::RfqPrecommitment(pos.clone()),
                );
                let mut r_bar = UiSurface::bar().child(r_btn);
                if let Some(pre) = sl.last_rfq_precommitment.clone() {
                    r_bar = r_bar.child(self.seal_copy("seal-copy-rfq", "Copy", pre, locked, cx));
                }
                let r_ttl = "Private Swap / RFQ Receiving Precommitment";
                let r_sel = sl.last_rfq_precommitment.is_some();
                rows.push(Row::selectable(
                    "seal-rfq-row",
                    r_ttl,
                    rfq_sub,
                    r_sel,
                    r_bar,
                    cx,
                ));
            }
            SealTab::Backup => {
                let bkp = sl.disk.backups_by_deployment.get(&reg.pins.deployment_id);
                let b_sub = match bkp {
                    Some(b) if b.stale_reason.is_some() => {
                        let r = b.stale_reason.as_deref().unwrap_or_default();
                        format!("{r} (last: {})", mid(&b.path, 42))
                    }
                    Some(b) => {
                        let h = &b.sha256_hex[..12.min(b.sha256_hex.len())];
                        format!("Verified 0600 archive {} · sha256:{h}…", mid(&b.path, 42))
                    }
                    None => BACKUP_WARNING.into(),
                };
                let b1 = pri(
                    "seal-export-backup",
                    "Export 0600 Backup…",
                    !ready_off,
                    J::ExportBackup,
                );
                let v_dis = locked || busy || !live_ok || !has_bin;
                let b2 = act(
                    "seal-verify-backup",
                    "Verify Backup…",
                    v_dis,
                    J::VerifyBackupFile,
                );
                let b3 = act(
                    "seal-import-backup",
                    "Import Backup…",
                    !ready_net,
                    J::AccountImportBackup,
                );
                let b_btns = UiSurface::bar().child(b1).child(b2).child(b3);
                let b_ttl = "Encrypted 0600 Backup (Export & Verify Work Offline)";
                rows.push(Row::selectable(
                    "seal-backup-ops",
                    b_ttl,
                    b_sub,
                    bkp.is_some(),
                    b_btns,
                    cx,
                ));
                if let Some(words) = sl.one_time_recovery_words.clone() {
                    let cb = self.seal_copy(
                        "seal-copy-words",
                        "Copy (30s Scrub)",
                        words.clone(),
                        locked,
                        cx,
                    );
                    let on_w = cx.listener(|t, _, _, cx| {
                        t.pf_update(cx, |s| wipe_opt_secret(&mut s.seal.one_time_recovery_words));
                    });
                    let wipe = Btn::of(
                        "seal-wipe-words",
                        "Wipe From Screen",
                        Btn::Primary,
                        false,
                        on_w,
                    );
                    let w_ttl = "One-Time 24 Recovery Words (Save Now — Never Stored Plaintext)";
                    let w_sub = mask_if_shielded(&words, h);
                    rows.push(Row::selectable(
                        "seal-one-time-words",
                        w_ttl,
                        w_sub,
                        true,
                        Btn::pair(cb, wipe),
                        cx,
                    ));
                }
                fstrip(&mut rows, &[("seal-words-in", 280., S_WORDS)]);
                let wc = sl.drafts[S_WORDS].split_whitespace().count();
                let w_sub = format!(
                    "24 words rebuild on-chain notes; encrypted backup restores memos & RFQ legs ({wc}/24 words entered)."
                );
                let nl = (
                    "seal-account-new",
                    "Create New Account",
                    !ready_net,
                    J::AccountNew,
                );
                let rj = J::AccountImportWords(sl.drafts[S_WORDS].clone());
                let nr = (
                    "seal-import-words",
                    "Restore 24 Words",
                    !ready_net || wc != 24,
                    rj,
                );
                rows.push(self.seal_pair(
                    "Create or Restore 24-Word SEAL Account",
                    w_sub,
                    nl,
                    nr,
                    cx,
                ));
            }
        }

        let title = pick(
            SEAL_MAINNET_AUDITED,
            "SEAL Audited Build",
            "Sepolia Testnet Preview — Mainnet Compile-Locked Off",
        );
        let page = FormPageBuilder::new("seal-panel")
            .gap(12.)
            .standalone(packs_hook, cx)
            .standalone(mount, cx)
            .standalone(tabs, cx)
            .banner(
                NoticeTone::SecurityOrange,
                title,
                Some(SECURITY_DISCLOSURE.into()),
                cx,
            )
            .metrics(metrics, cx)
            .bare_section("seal-core-group", cx)
            .rows(rows)
            .finish(cx);
        div().w_full().min_w_0().child(page)
    }
}
