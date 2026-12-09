//! Trust & Proofs on Windows: NEAR hardware checks in this session, this copy's release facts,
//! zkAPI deposit expiry, and redacted cloud Chat receipts in the Mac's exact receipt format.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use chrono::{DateTime, Utc};
use cloak_core::{
    CloakConfig, MAX_RECEIPT_FILE_BYTES, ProofFreshness, ReceiptBundle, ReceiptBundleCheck,
    ReceiptId, ReceiptTime, TrustAttestationSummary as AttestationSummary,
    TrustBuildPosture as BuildPosture, TrustReceiptEntry as ReceiptEntry,
    TrustSignatureSummary as SignatureSummary, TrustUsageSummary, format_diem, format_micro_usd,
    read_capped, sha256_file_hex, sha256_hex, verify_receipt_bundle_bytes,
};
use cloak_door::{NearAttestationProof, VeniceCost, locate_near_sidecar};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use tokio::sync::OnceCell;

use crate::contract::{
    DoorRoute, NearSignatureDto, NearSignedDto, SecurityProfile, SentRequestDto, VenicePays,
};
use crate::{AppError, CloakRuntime, DEFAULT_NEAR_MODEL, platform_io};

const MAX_CRYPTO_SESSIONS: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassedCheck {
    proof: NearAttestationProof,
    via_tor: bool,
}

impl PassedCheck {
    fn checked_at(&self) -> Option<DateTime<Utc>> {
        DateTime::from_timestamp(i64::try_from(self.proof.passed_at).ok()?, 0)
    }
    fn attestation(&self, model: &str) -> Option<AttestationSummary> {
        Some(AttestationSummary {
            checked_at: ReceiptTime::new(self.checked_at()?),
            is_hybrid_post_quantum_tls: self.proof.hybrid_pqc,
            model_id: model.to_string(),
            tls_key_exchange: self.proof.tls_key_exchange.clone(),
            tls_protocol: self.proof.tls_protocol.clone(),
        })
    }
    fn details(&self) -> Option<HardwareCheckDto> {
        Some(HardwareCheckDto {
            checked_at: self.checked_at()?, model_servers: self.proof.model_servers, gpus: self.proof.gpus,
            tls_protocol: self.proof.tls_protocol.clone(), tls_cipher_suite: self.proof.tls_cipher_suite.clone(),
            tls_key_exchange: self.proof.tls_key_exchange.clone(), post_quantum: self.proof.hybrid_pqc, via_tor: self.via_tor,
        })
    }
}

#[derive(Debug, Default)]
struct TrustSession {
    checks: HashMap<String, PassedCheck>,
    check_stop: Option<&'static str>,
    receipts: Vec<ReceiptEntry>,
    sessions: VecDeque<CryptoSessionDto>,
}

#[derive(Debug, Default)]
pub struct TrustState {
    session: Mutex<TrustSession>,
    release: OnceCell<ReleaseDto>,
}

impl TrustState {
    fn session(&self) -> MutexGuard<'_, TrustSession> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn check_passed(&self, model: &str, proof: &NearAttestationProof, via_tor: bool) {
        let mut s = self.session();
        s.checks.insert(model.to_string(), PassedCheck { proof: proof.clone(), via_tor });
        s.check_stop = None;
        if let Some(kex) = &proof.tls_key_exchange {
            s.sessions.push_front(CryptoSessionDto {
                recorded_at: Utc::now(), via_tor,
                tls_protocol: proof.tls_protocol.clone().unwrap_or_else(|| "TLS".to_string()),
                tls_key_exchange: kex.clone(),
            });
            s.sessions.truncate(MAX_CRYPTO_SESSIONS);
        }
    }

    fn sessions(&self) -> Vec<CryptoSessionDto> { self.session().sessions.iter().cloned().collect() }

    pub fn check_stopped(&self, model: &str, code: &str) {
        let mut s = self.session();
        s.checks.remove(model);
        s.check_stop = Some(stop_reason(code));
    }

    pub fn clear_checks(&self) {
        let mut s = self.session();
        s.checks.clear();
        s.check_stop = None;
    }

    pub fn record_receipt(&self, entry: ReceiptEntry) {
        let mut s = self.session();
        s.receipts.retain(|kept| kept.receipt_id != entry.receipt_id);
        s.receipts.push(entry);
    }

    pub fn remove_receipts_by_str(&self, raw_ids: &[String]) {
        let parsed: Vec<ReceiptId> = raw_ids.iter().filter_map(|s| ReceiptId::parse(s)).collect();
        if !parsed.is_empty() {
            self.session().receipts.retain(|kept| !parsed.contains(&kept.receipt_id));
        }
    }

    fn receipt(&self, id: ReceiptId) -> Option<ReceiptEntry> {
        self.session().receipts.iter().find(|kept| kept.receipt_id == id).cloned()
    }

    fn view(&self, model: &str) -> (Option<PassedCheck>, Option<&'static str>, Vec<ReceiptEntry>) {
        let s = self.session();
        (s.checks.get(model).cloned(), s.check_stop, s.receipts.clone())
    }
}

pub fn stop_drops_check(code: &str) -> bool {
    matches!(
        code,
        "attestation_failed" | "near_unreachable" | "near_sidecar_missing" | "near_sidecar_changed"
            | "near_sidecar_spawn_failed" | "near_sidecar_io" | "near_sidecar_empty"
            | "near_timed_out" | "invalid_upstream_response"
    )
}

fn stop_reason(code: &str) -> &'static str {
    match code {
        "attestation_failed" => "NEAR's hardware proof didn't pass Cloak's check.",
        "near_unreachable" => "Cloak couldn't reach NEAR to check its hardware.",
        "near_timed_out" => "NEAR didn't answer the hardware check in time.",
        "near_sidecar_missing" => "The part of Cloak that checks NEAR is missing. Reinstall Cloak.",
        "near_sidecar_changed" => "The part of Cloak that checks NEAR has changed. Reinstall Cloak.",
        "near_sidecar_spawn_failed" | "near_sidecar_io" | "near_sidecar_empty" | "invalid_upstream_response" =>
            "The part of Cloak that checks NEAR stopped before it finished.",
        _ => "The last hardware check didn't finish.",
    }
}

// ---------------------------------------------------------------------------
// Receipts in the Mac's format (backed directly by `cloak_core::trust_bundle`)
// ---------------------------------------------------------------------------

fn windows_build_posture(release: String, security_profile: &str, binary_sha256: Option<String>) -> BuildPosture {
    BuildPosture {
        apple_cd_hash: None, apple_team_id: None, binary_sha256, pq_key_fingerprint: None,
        release, security_profile: security_profile.to_string(),
    }
}

fn signature_summary(signature: &NearSignatureDto) -> SignatureSummary {
    let verified = |kind: &str, s: &NearSignedDto| SignatureSummary {
        chat_id: Some(s.completion.clone()), kind: kind.to_string(),
        request_hash: Some(s.request_hash.clone()), response_hash: Some(s.response_hash.clone()),
        signing_address: Some(s.signer_key.clone()), signing_algo: Some(s.algorithm.clone()), verified: true,
    };
    let unverified = |chat_id: Option<String>| SignatureSummary {
        chat_id, kind: "unverified".to_string(), request_hash: None, response_hash: None,
        signing_address: None, signing_algo: None, verified: false,
    };
    match signature {
        NearSignatureDto::ModelVerified(s) => verified("provider_tee", s),
        NearSignatureDto::GatewayVerified(s) => verified("gateway", s),
        NearSignatureDto::Unavailable { completion } => unverified(completion.clone()),
        NearSignatureDto::InvalidBlocked | NearSignatureDto::UnavailableBlocked => unverified(None),
    }
}

pub fn receipt_entry_from_sent(sent: &SentRequestDto, signature: Option<&NearSignatureDto>, restored: u32) -> Result<ReceiptEntry, AppError> {
    receipt_entry_from_sent_with_usage(sent, signature, restored, None)
}

pub fn receipt_entry_from_sent_with_usage(
    sent: &SentRequestDto, signature: Option<&NearSignatureDto>, restored: u32, usage: Option<TrustUsageSummary>,
) -> Result<ReceiptEntry, AppError> {
    let unreadable = || AppError::InvalidInput("Cloak couldn't read this turn's details.".into());
    let (receipt_id, sent_at) = (ReceiptId::parse(&sent.turn_id).ok_or_else(unreadable)?, ReceiptTime::parse(&sent.sent_at).ok_or_else(unreadable)?);
    let mut replaced_kinds = sent.masked_kinds.clone();
    replaced_kinds.sort();
    replaced_kinds.dedup();
    Ok(ReceiptEntry {
        degraded_notice: None, destination: sent.destination.clone(), model_name: sent.model.clone(),
        near_signature: signature.map(signature_summary), outgoing_text_sha256: sha256_hex(sent.message.as_bytes()),
        prior_turn_count: i64::from(sent.earlier_messages / 2), provider_name: sent.route.display_name().to_string(),
        receipt_id, replaced_kinds, replacement_count: i64::from(sent.masked_count),
        restored_placeholder_count: i64::from(restored), rewritten_locally: sent.rewritten_locally, sent_at,
        spending_detail: sent.spending_detail.clone(), spending_method: sent.spending_method.clone(),
        transport: if sent.via_tor { "Tor" } else { "Direct HTTPS" }.to_string(), usage,
    })
}

pub fn build_turn_usage(
    route: DoorRoute, venice_pays: VenicePays, venice_cost: Option<&VeniceCost>, failed_or_stopped: bool,
) -> TrustUsageSummary {
    let unresolved = |funding_kind: &str, rail_label: &str, ok_note: &str, fail_note: &str| TrustUsageSummary {
        compute_value_micro_usd: None, cost_source: "unknown".to_string(), diem_credits_micro_usd: None,
        eth_spent_gwei: None, funding_kind: funding_kind.to_string(),
        note: if failed_or_stopped { fail_note } else { ok_note }.to_string(),
        rail_label: Some(rail_label.to_string()), status: "unresolved".to_string(), usd_credits_micro_usd: None,
    };
    match route {
        DoorRoute::Venice => {
            let (funding_kind, rail_label, rep_note) = match venice_pays {
                VenicePays::Key => ("account_credit", "Venice account — DIEM / credits", "Reported by Venice API key."),
                VenicePays::Wallet => ("wallet_payment", "Base USDC wallet (Venice x402)", "Reported by Venice wallet payment."),
            };
            if !failed_or_stopped && let Some(cost) = venice_cost && cost.has_reported_component() {
                return TrustUsageSummary {
                    compute_value_micro_usd: cost.total_compute_micro_usd(), cost_source: "reported".to_string(),
                    diem_credits_micro_usd: cost.diem_micro_units(), eth_spent_gwei: None,
                    funding_kind: funding_kind.to_string(), note: rep_note.to_string(),
                    rail_label: Some(rail_label.to_string()), status: "settled".to_string(),
                    usd_credits_micro_usd: cost.usd_micro_units(),
                };
            }
            unresolved(funding_kind, rail_label, "Venice omitted usage cost in this response.", "Turn stopped or failed before Venice reported usage.")
        }
        DoorRoute::Near => unresolved("account_credit", "NEAR AI account (API key)", "Billed to your NEAR AI account; per-turn USD cost was not returned.", "Turn stopped or failed before NEAR AI completed."),
        DoorRoute::Tempo => unresolved("wallet_payment", "Tempo USDC.e wallet (Boundless)", "Paid from your Tempo USDC.e channel.", "Turn stopped or failed before Boundless settled."),
        DoorRoute::Surplus => unresolved("wallet_payment", "Surplus Intelligence (Base USDC / API key)", "Routed through Surplus Intelligence (see per-turn routing receipt).", "Turn stopped or failed before Surplus Intelligence settled."),
        DoorRoute::Zkapi => unresolved("wallet_payment", "Ethereum ETH deposit (zkAPI)", "Deducted from your 30-day zkAPI ETH deposit.", "Turn stopped or failed before zkAPI settled."),
        DoorRoute::PrimeInference | DoorRoute::OpenRouter | DoorRoute::Engy | DoorRoute::DeepInfra | DoorRoute::AkashMl | DoorRoute::Chutes =>
            unresolved("account_credit", &format!("{} account (API key)", route.display_name()), "Billed to your provider account; per-turn USD cost pending reconciliation.", "Turn stopped or failed — exact provider charge is CostPending/unresolved."),
        DoorRoute::Local => TrustUsageSummary {
            compute_value_micro_usd: Some(0), cost_source: "reported".to_string(), diem_credits_micro_usd: None,
            eth_spent_gwei: None, funding_kind: "account_credit".to_string(), note: "Local inference on this PC.".to_string(),
            rail_label: Some("Local AI".to_string()), status: "settled".to_string(), usd_credits_micro_usd: None,
        },
    }
}

fn format_usage_totals(t: &cloak_core::ReceiptUsageTotals) -> Option<String> {
    if t.usage_entry_count == 0 { return None; }
    let mut parts = Vec::new();
    if t.total_diem_micro_usd > 0 { parts.push(format!("{} DIEM", format_diem(t.total_diem_micro_usd))); }
    if t.total_usd_credits_micro_usd > 0 { parts.push(format!("{} credits", format_micro_usd(t.total_usd_credits_micro_usd))); }
    if t.total_eth_spent_gwei > 0 { parts.push(format!("{:.6} ETH", t.total_eth_spent_gwei as f64 / 1_000_000_000.0)); }
    if t.total_compute_value_micro_usd > 0 { parts.push(format!("{} compute", format_micro_usd(t.total_compute_value_micro_usd))); }
    if t.unresolved_usage_count > 0 { parts.push(format!("{} unresolved", t.unresolved_usage_count)); }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[derive(Debug)]
struct SavedReceipts { bytes: Vec<u8>, digest: String, entry_count: usize }

fn receipt_bundle(
    entries: Vec<ReceiptEntry>, build: BuildPosture, tee_attestation: Option<AttestationSummary>, exported_at: DateTime<Utc>,
) -> serde_json::Result<SavedReceipts> {
    let bundle = ReceiptBundle::build(entries, build, tee_attestation, exported_at)?;
    Ok(SavedReceipts { bytes: bundle.to_mac_pretty_json()?, digest: bundle.bundle_sha256, entry_count: bundle.entries.len() })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ReceiptCheck {
    Intact { entry_count: usize, release: String, bundle_sha256: String },
    Altered, Unsupported, Unreadable, TooLarge,
}

fn map_bundle_check(check: ReceiptBundleCheck) -> (ReceiptCheck, Option<String>) {
    match check {
        ReceiptBundleCheck::Intact { entry_count, release, bundle_sha256, usage_totals, .. } =>
            (ReceiptCheck::Intact { entry_count, release, bundle_sha256 }, format_usage_totals(&usage_totals)),
        ReceiptBundleCheck::Altered => (ReceiptCheck::Altered, None),
        ReceiptBundleCheck::Unsupported { .. } => (ReceiptCheck::Unsupported, None),
        ReceiptBundleCheck::Unreadable => (ReceiptCheck::Unreadable, None),
        ReceiptBundleCheck::TooLarge => (ReceiptCheck::TooLarge, None),
    }
}

fn check_receipt_file_with_usage(path: &Path) -> (ReceiptCheck, Option<String>) {
    match std::fs::File::open(path).and_then(|file| read_capped(file, MAX_RECEIPT_FILE_BYTES)) {
        Ok(Some(bytes)) => map_bundle_check(verify_receipt_bundle_bytes(&bytes)),
        Ok(None) => (ReceiptCheck::TooLarge, None),
        Err(_) => (ReceiptCheck::Unreadable, None),
    }
}

fn chat_receipt(
    state: &TrustState, request: &SentRequestDto, signature: Option<&NearSignatureDto>, restored_count: Option<u32>,
) -> Result<ReceiptEntry, AppError> {
    let id = ReceiptId::parse(&request.turn_id).ok_or_else(|| AppError::InvalidInput("Cloak couldn't read this turn's details.".into()))?;
    if let Some(kept) = state.receipt(id) { return Ok(kept); }
    if let Some(restored) = restored_count { return receipt_entry_from_sent(request, signature, restored); }
    if request.masked_count > 0 {
        return Err(AppError::NotFound(
            "Cloak can't rebuild this receipt after a restart, because it no longer knows how many masked details came back in the reply.".into(),
        ));
    }
    receipt_entry_from_sent(request, signature, 0)
}

// ---------------------------------------------------------------------------
// The screen DTOs
// ---------------------------------------------------------------------------

camel_struct!(@ser pub struct HardwareCheckDto {
    checked_at: DateTime<Utc>, model_servers: usize, gpus: usize,
    tls_protocol: Option<String>, tls_cipher_suite: Option<String>, tls_key_exchange: Option<String>,
    post_quantum: bool, via_tor: bool,
});
camel_struct!(@ser_eq pub struct CryptoSessionDto {
    recorded_at: DateTime<Utc>, via_tor: bool, tls_protocol: String, tls_key_exchange: String,
});
camel_struct!(@ser pub struct HardwareDto {
    allows_near: bool, model: String, near_tor: bool, tor_running: bool, helper_installed: bool,
    require_signature: bool, freshness: ProofFreshness, check: Option<HardwareCheckDto>,
    check_stop: Option<&'static str>, sessions: Vec<CryptoSessionDto>,
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SignatureStatus { Signed, Unsigned, Altered, Untrusted, Unverified }

camel_struct!(@ser_eq pub struct CodeSignatureDto {
    status: SignatureStatus, detail: String, signer: Option<String>, thumbprint: Option<String>,
});
impl CodeSignatureDto {
    fn unverified(detail: String) -> Self { Self { status: SignatureStatus::Unverified, detail, signer: None, thumbprint: None } }
}

camel_struct!(@ser pub struct VerificationCommandDto { label: &'static str, command: String });
camel_struct!(@ser pub struct ReleaseDto {
    version: String, binary_sha256: Option<String>, signature: CodeSignatureDto,
    update_key_id: Option<String>, commands: Vec<VerificationCommandDto>,
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ExpiryDto { Off, NotRunning, NoDeposit, Deposit { expires_at: DateTime<Utc> }, Unreadable { reason: String } }

camel_struct!(@ser pub struct TrustProofsSnapshotDto {
    profile: SecurityProfile, hardware: HardwareDto, release: ReleaseDto,
    expiry: ExpiryDto, expiry_care: crate::expiry_care::ExpiryCareDto, receipts: Vec<ReceiptEntry>,
});
camel_struct!(@ser pub struct ExportTrustBundleResultDto { file_name: String, bundle_sha256: String, entry_count: usize });
camel_struct!(@ser pub struct VerifyReceiptBundleResultDto {
    file_name: String, #[serde(flatten)] check: ReceiptCheck,
    #[serde(skip_serializing_if = "Option::is_none")] usage_summary: Option<String>,
});
camel_struct!(@ser_eq pub struct ExpiryTestAlertResultDto { ok: bool, message: String });

fn selected_near_model(cfg: &CloakConfig) -> String {
    cfg.chat_models.get(&cloak_core::DoorRoute::Near).filter(|m| !m.trim().is_empty()).cloned()
        .unwrap_or_else(|| DEFAULT_NEAR_MODEL.to_string())
}

fn expiry_from_view(view: serde_json::Value) -> ExpiryDto {
    let unreadable = || ExpiryDto::Unreadable { reason: "Cloak couldn't read the deposit details.".to_string() };
    let Some(wallet) = view.get("wallet").and_then(|v| v.as_object()) else { return unreadable(); };
    match wallet.get("note") {
        None | Some(serde_json::Value::Null) => ExpiryDto::NoDeposit,
        Some(note) => note.get("expiry_ts").and_then(|v| v.as_i64())
            .and_then(|ts| DateTime::from_timestamp(ts, 0))
            .map_or_else(unreadable, |expires_at| ExpiryDto::Deposit { expires_at }),
    }
}

async fn deposit_expiry(runtime: &CloakRuntime, allows_zkapi: bool) -> ExpiryDto {
    if !allows_zkapi { return ExpiryDto::Off; }
    let Some(zkapi) = runtime.current_zkapi_client() else { return ExpiryDto::NotRunning; };
    match zkapi.view_deposit(false).await {
        Ok(view) => expiry_from_view(view),
        Err(f) => { crate::note_failure("zkapi", &f); ExpiryDto::Unreadable { reason: f.message } }
    }
}

async fn release_facts(app: &AppHandle) -> ReleaseDto {
    let (version, update_key_id) = (app.package_info().version.to_string(), update_key_id(app));
    let Ok(exe) = std::env::current_exe() else {
        return ReleaseDto {
            version, binary_sha256: None,
            signature: CodeSignatureDto::unverified("Cloak couldn't find its own program file.".to_string()),
            update_key_id, commands: Vec::new(),
        };
    };
    let hashed = exe.clone();
    let binary_sha256 = tokio::task::spawn_blocking(move || sha256_file_hex(&hashed)).await.ok().and_then(Result::ok);
    let signature = code_signature(&exe).await;
    ReleaseDto { commands: verification_commands(&version, &exe), version, binary_sha256, signature, update_key_id }
}

fn update_key_id(app: &AppHandle) -> Option<String> {
    minisign_key_id(app.config().plugins.0.get("updater")?.get("pubkey")?.as_str()?)
}

fn minisign_key_id(pubkey: &str) -> Option<String> {
    let text = String::from_utf8(base64_decode(pubkey)?).ok()?;
    let key = base64_decode(text.lines().nth(1)?)?;
    (key.len() == 42 && key.starts_with(b"Ed")).then(|| key[2..10].iter().rev().map(|b| format!("{b:02X}")).collect())
}

fn base64_decode(text: &str) -> Option<Vec<u8>> { STANDARD_NO_PAD.decode(text.trim().trim_end_matches('=')).ok() }

fn verification_commands(version: &str, exe: &Path) -> Vec<VerificationCommandDto> {
    #[cfg(target_os = "linux")]
    { linux_verification_commands(version, exe) }
    #[cfg(not(target_os = "linux"))]
    {
        let app = powershell_literal(&exe.to_string_lossy());
        let installer = format!("\"$HOME\\Downloads\\Regents Cloak_{version}_x64-setup.exe\"");
        let fp = |p: &str| format!("Get-FileHash -Algorithm SHA256 -LiteralPath {p}");
        let sig = |p: &str| format!("Get-AuthenticodeSignature -LiteralPath {p} | Format-List Status, SignerCertificate");
        vec![
            VerificationCommandDto { label: "App fingerprint", command: fp(&app) },
            VerificationCommandDto { label: "App signature", command: sig(&app) },
            VerificationCommandDto { label: "Installer fingerprint", command: fp(&installer) },
            VerificationCommandDto { label: "Installer signature", command: sig(&installer) },
        ]
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn sh_single_quote(text: &str) -> String { format!("'{}'", text.replace('\'', "'\\''")) }

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn linux_verification_commands(version: &str, exe: &Path) -> Vec<VerificationCommandDto> {
    let app = sh_single_quote(&exe.to_string_lossy());
    vec![
        VerificationCommandDto { label: "App fingerprint", command: format!("sha256sum {app}") },
        VerificationCommandDto { label: "Package integrity", command: "dpkg -V regents-cloak 2>/dev/null || rpm -V regents-cloak 2>/dev/null || echo 'Verify AppImage SHA-256 against GitHub Releases'".into() },
        VerificationCommandDto { label: "Installer fingerprint", command: format!("sha256sum ~/Downloads/*cloak*{version}*") },
    ]
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn powershell_literal(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('\'');
    for ch in text.chars() {
        if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') { quoted.push(ch); }
        quoted.push(ch);
    }
    quoted.push('\'');
    quoted
}

// ---------------------------------------------------------------------------
// Windows checks
// ---------------------------------------------------------------------------

#[cfg(windows)]
const AUTHENTICODE_SCRIPT: &str = "$ErrorActionPreference='Stop';$s=Get-AuthenticodeSignature -LiteralPath $env:CLOAK_VERIFY_TARGET;$sub=$null;$tp=$null;if($null -ne $s.SignerCertificate){$sub=[string]$s.SignerCertificate.Subject;$tp=[string]$s.SignerCertificate.Thumbprint};[PSCustomObject]@{status=[string]$s.Status;message=[string]$s.StatusMessage;subject=$sub;thumbprint=$tp}|ConvertTo-Json -Compress";

#[cfg(windows)]
const TOAST_SCRIPT: &str = "$ErrorActionPreference='Stop';try{[Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]|Out-Null;[Windows.Data.Xml.Dom.XmlDocument,Windows.Data.Xml.Dom.XmlDocument,ContentType=WindowsRuntime]|Out-Null;$n=[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('sh.regents.cloak');$st=[string]$n.Setting;if($st -in @('DisabledForApplication','DisabledForUser','DisabledByGroupPolicy','DisabledByManifest')){$st}else{$x=New-Object Windows.Data.Xml.Dom.XmlDocument;$x.LoadXml('<toast><visual><binding template=''ToastGeneric''><text>Test alert</text><text>Windows can show alerts from Cloak.</text></binding></visual></toast>');$n.Show([Windows.UI.Notifications.ToastNotification]::new($x));'Accepted'}}catch{'Error: '+$_.Exception.Message}";

#[cfg(windows)]
async fn code_signature(exe: &Path) -> CodeSignatureDto {
    match platform_io::run_powershell(AUTHENTICODE_SCRIPT, Some(("CLOAK_VERIFY_TARGET", exe.as_os_str()))).await {
        Ok(answer) => authenticode_signature(&answer),
        Err(reason) => CodeSignatureDto::unverified(reason),
    }
}
#[cfg(target_os = "linux")]
async fn code_signature(exe: &Path) -> CodeSignatureDto {
    let run = |bin: &'static str, args: &[&str]| {
        let mut cmd = tokio::process::Command::new(bin);
        cmd.args(args);
        platform_io::run_bounded(cmd, std::time::Duration::from_secs(6))
    };
    let exe_str = exe.to_string_lossy();
    if let Ok(owner) = run("dpkg", &["-S", &exe_str]).await && owner.status.success() {
        let pkg = String::from_utf8_lossy(&owner.stdout).split(':').next().unwrap_or("regents-cloak").trim().to_string();
        if let Ok(verify) = run("dpkg", &["-V", &pkg]).await {
            let stdout = String::from_utf8_lossy(&verify.stdout);
            return if verify.status.success() && stdout.trim().is_empty() {
                CodeSignatureDto { status: SignatureStatus::Signed, detail: format!("dpkg verified installed files for {pkg}."), signer: Some(format!("Debian package ({pkg})")), thumbprint: None }
            } else {
                CodeSignatureDto { status: SignatureStatus::Altered, detail: format!("dpkg reported modified files for {pkg}."), signer: Some(format!("Debian package ({pkg})")), thumbprint: None }
            };
        }
    }
    if let Ok(owner) = run("rpm", &["-qf", &exe_str]).await && owner.status.success() {
        let pkg = String::from_utf8_lossy(&owner.stdout).trim().to_string();
        if let Ok(verify) = run("rpm", &["-V", &pkg]).await {
            let stdout = String::from_utf8_lossy(&verify.stdout);
            return if verify.status.success() && stdout.trim().is_empty() {
                CodeSignatureDto { status: SignatureStatus::Signed, detail: format!("rpm verified installed files for {pkg}."), signer: Some(format!("RPM package ({pkg})")), thumbprint: None }
            } else {
                CodeSignatureDto { status: SignatureStatus::Altered, detail: format!("rpm reported modified files for {pkg}."), signer: Some(format!("RPM package ({pkg})")), thumbprint: None }
            };
        }
    }
    CodeSignatureDto::unverified("Verify the SHA-256 fingerprint above against GitHub Releases (AppImage or standalone binary).".into())
}
#[cfg(not(any(windows, target_os = "linux")))]
async fn code_signature(_exe: &Path) -> CodeSignatureDto { CodeSignatureDto::unverified("Signature checks run on Windows and Linux.".to_string()) }

#[derive(Deserialize)]
#[cfg_attr(not(windows), allow(dead_code))]
struct AuthenticodeAnswer { status: String, message: Option<String>, subject: Option<String>, thumbprint: Option<String> }

#[cfg_attr(not(windows), allow(dead_code))]
fn authenticode_signature(answer: &str) -> CodeSignatureDto {
    let Ok(a) = serde_json::from_str::<AuthenticodeAnswer>(answer) else {
        return CodeSignatureDto::unverified("Windows couldn't check the signature.".to_string());
    };
    let filled = |t: Option<String>| t.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let (status, detail) = match a.status.as_str() {
        "Valid" => (SignatureStatus::Signed, "Windows checked the signature on this copy of Cloak.".to_string()),
        "NotSigned" => (SignatureStatus::Unsigned, "This copy of Cloak isn't signed.".to_string()),
        "HashMismatch" => (SignatureStatus::Altered, "This copy of Cloak changed after it was signed.".to_string()),
        "NotTrusted" => (SignatureStatus::Untrusted, "Windows doesn't trust the certificate that signed this copy.".to_string()),
        _ => (SignatureStatus::Unverified, filled(a.message).unwrap_or_else(|| "Windows couldn't check the signature.".to_string())),
    };
    CodeSignatureDto { status, detail, signer: filled(a.subject), thumbprint: filled(a.thumbprint) }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn toast_outcome(answer: &str) -> ExpiryTestAlertResultDto {
    if answer == "Accepted" {
        return ExpiryTestAlertResultDto { ok: true, message: "Windows accepted the test alert.".to_string() };
    }
    let message = platform_io::toast_refusal_reason(answer).map(str::to_string).unwrap_or_else(|| {
        answer.strip_prefix("Error: ").map_or_else(
            || "Windows gave no clear answer about the test alert.".to_string(),
            |r| format!("Windows didn't show the test alert: {r}"),
        )
    });
    ExpiryTestAlertResultDto { ok: false, message }
}

#[cfg(windows)]
async fn test_alert() -> ExpiryTestAlertResultDto {
    match platform_io::run_powershell(TOAST_SCRIPT, None).await {
        Ok(answer) => toast_outcome(&answer),
        Err(message) => ExpiryTestAlertResultDto { ok: false, message },
    }
}
#[cfg(target_os = "linux")]
async fn test_alert() -> ExpiryTestAlertResultDto {
    match crate::expiry_care::send_linux_notice("Test alert", "Linux desktop notifications are working for Cloak.").await {
        Ok(()) => ExpiryTestAlertResultDto { ok: true, message: "Linux desktop accepted the test alert.".into() },
        Err(message) => ExpiryTestAlertResultDto { ok: false, message },
    }
}
#[cfg(not(any(windows, target_os = "linux")))]
async fn test_alert() -> ExpiryTestAlertResultDto { ExpiryTestAlertResultDto { ok: false, message: "Test alerts run on Windows and Linux.".to_string() } }

async fn save_receipt_file(app: AppHandle, title: &'static str, file_name: String, bytes: Vec<u8>) -> Result<Option<String>, AppError> {
    platform_io::save_owner_only_dialog(app, title, file_name, "Receipt", "json", bytes, "Cloak couldn't save the receipt file.").await
}

fn unwritable(_: serde_json::Error) -> AppError { AppError::Storage("Cloak couldn't write the receipt.".to_string()) }

#[tauri::command]
pub async fn get_trust_proofs_snapshot(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<TrustProofsSnapshotDto, AppError> {
    let cfg = runtime.door_state.config();
    let (profile, model) = (cfg.security_profile(), selected_near_model(&cfg));
    let (check, check_stop, mut receipts) = runtime.trust_state.view(&model);
    receipts.sort_by_key(|a| std::cmp::Reverse(a.sent_at));
    let hardware = HardwareDto {
        allows_near: profile.allows_near(), model, near_tor: cfg.firewall_snapshot.near_tor,
        tor_running: runtime.tor_manager.socks_addr().is_some(), helper_installed: locate_near_sidecar().is_some(),
        require_signature: cfg.firewall_snapshot.near_require_signature, freshness: cfg.proof_freshness,
        check: check.as_ref().and_then(PassedCheck::details), check_stop, sessions: runtime.trust_state.sessions(),
    };
    let release = runtime.trust_state.release.get_or_init(|| release_facts(&app)).await.clone();
    let expiry = deposit_expiry(&runtime, profile.allows_zkapi()).await;
    let observed_expiry = match &expiry {
        ExpiryDto::Deposit { expires_at } => {
            let ts = u64::try_from(expires_at.timestamp()).ok();
            if ts.is_some() { crate::expiry_care::sync_observed_expiry(&runtime, ts); }
            ts
        }
        ExpiryDto::NoDeposit => { crate::expiry_care::sync_observed_expiry(&runtime, None); None }
        _ => None,
    };
    let expiry_care = crate::expiry_care::care_snapshot(&runtime, observed_expiry);
    Ok(TrustProofsSnapshotDto { profile, hardware, release, expiry, expiry_care, receipts })
}

#[tauri::command]
pub async fn export_trust_receipt_bundle(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<Option<ExportTrustBundleResultDto>, AppError> {
    let cfg = runtime.door_state.config();
    let model = selected_near_model(&cfg);
    let (check, _, receipts) = runtime.trust_state.view(&model);
    let release = runtime.trust_state.release.get_or_init(|| release_facts(&app)).await;
    let build = windows_build_posture(release.version.clone(), cfg.security_profile().title(), release.binary_sha256.clone());
    let exported_at = Utc::now();
    let saved = receipt_bundle(receipts, build, check.and_then(|c| c.attestation(&model)), exported_at).map_err(unwritable)?;
    let file_name = format!("cloak-trust-receipts-{}.json", exported_at.format("%Y-%m-%dT%H-%M-%SZ"));
    Ok(save_receipt_file(app, "Export Receipts", file_name, saved.bytes).await?.map(|file_name| ExportTrustBundleResultDto {
        file_name, bundle_sha256: saved.digest, entry_count: saved.entry_count,
    }))
}

#[tauri::command]
pub async fn export_chat_receipt(
    app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>, request: SentRequestDto,
    signature: Option<NearSignatureDto>, restored_count: Option<u32>,
) -> Result<Option<String>, AppError> {
    let entry = chat_receipt(&runtime.trust_state, &request, signature.as_ref(), restored_count)?;
    let file_name = format!("cloak-receipt-{}.json", &entry.receipt_id.as_uuid().to_string()[..8]);
    let build = windows_build_posture(app.package_info().version.to_string(), runtime.door_state.config().security_profile().title(), None);
    let saved = receipt_bundle(vec![entry], build, None, Utc::now()).map_err(unwritable)?;
    let digest_start = saved.digest[..10].to_string();
    Ok(save_receipt_file(app, "Export Receipt", file_name, saved.bytes).await?.map(|_| digest_start))
}

#[tauri::command]
pub async fn verify_trust_receipt_file(app: AppHandle) -> Result<Option<VerifyReceiptBundleResultDto>, AppError> {
    let Some(path) = platform_io::pick_file_dialog(app, "Verify Receipt", "Receipt", "json").await? else { return Ok(None); };
    tokio::task::spawn_blocking(move || {
        let (check, usage_summary) = check_receipt_file_with_usage(&path);
        Ok(Some(VerifyReceiptBundleResultDto {
            file_name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            check, usage_summary,
        }))
    }).await.map_err(|_| AppError::Storage("Checking stopped before it finished.".to_string()))?
}

tauri_rt_cmd!(pub send_expiry_test_alert() -> ExpiryTestAlertResultDto, |rt| {
    let result = test_alert().await;
    if result.ok { rt.expiry_schedule.request_retry(); rt.expiry_nudge.notify_one(); }
    Ok(result)
});

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::mac_pretty_json;

    fn sent(turn_id: &str, sent_at: &str, masked_count: u32) -> SentRequestDto {
        SentRequestDto {
            turn_id: turn_id.to_string(), sent_at: sent_at.to_string(), route: DoorRoute::Near,
            model: "Qwen/Qwen3.8-27B".to_string(), destination: "cloud-api.near.ai (Intel TDX + GPU TEE)".to_string(),
            via_tor: true, message: "Email [EMAIL 1] about [PERSON 1]".to_string(), rewritten_locally: false,
            masked_count, masked_kinds: vec!["PERSON".into(), "EMAIL".into(), "EMAIL".into()],
            secrets_scrubbed: 0, secret_kinds: Vec::new(), earlier_messages: 2, note_files: Vec::new(),
            spending_method: "NEAR API key".to_string(), spending_detail: "Billed to your NEAR AI account.".to_string(),
        }
    }
    fn model_signature() -> NearSignatureDto {
        NearSignatureDto::ModelVerified(NearSignedDto {
            completion: "chatcmpl-123".into(), algorithm: "ecdsa".into(), signer_key: "0xAbC".into(),
            request_hash: "reqhash".into(), response_hash: "resphash".into(),
        })
    }
    fn proof(passed_at: u64) -> NearAttestationProof {
        NearAttestationProof {
            passed_at, model_servers: 2, gpus: 8, model_key: "key".into(), gateway_tls_key_sha256: "tls".into(),
            tls_protocol: Some("TLSv1.3".into()), tls_cipher_suite: Some("TLS_AES_256_GCM_SHA384".into()),
            tls_key_exchange: Some("X25519MLKEM768".into()), hybrid_pqc: true,
        }
    }
    fn check_receipt_bytes(bytes: &[u8]) -> ReceiptCheck { map_bundle_check(verify_receipt_bundle_bytes(bytes)).0 }
    fn at(text: &str) -> DateTime<Utc> { ReceiptTime::parse(text).unwrap().as_datetime() }

    fn fixture_bundle() -> SavedReceipts {
        let entry = receipt_entry_from_sent(&sent("11111111-2222-3333-4444-55555555aaaa", "2026-12-05T20:00:00Z", 2), Some(&model_signature()), 2).unwrap();
        let build = windows_build_posture("0.6.4".into(), "Private Cloud", Some("6c83abc132644423c307d9a2da938e8e21603067083ee83351ce4f78268cc8ed".into()));
        let check = PassedCheck { proof: proof(1_796_500_740), via_tor: true };
        let exported_at = at("2026-12-05T20:01:00Z") + chrono::Duration::milliseconds(750);
        receipt_bundle(vec![entry], build, check.attestation("Qwen/Qwen3.8-27B"), exported_at).unwrap()
    }

    const FIXTURE_CANONICAL: &str = concat!(
        r#"{"build":{"binarySHA256":"6c83abc132644423c307d9a2da938e8e21603067083ee83351ce4f78268cc8ed","release":"0.6.4","securityProfile":"Private Cloud"},"#,
        r#""entries":[{"destination":"cloud-api.near.ai (Intel TDX + GPU TEE)","modelName":"Qwen/Qwen3.8-27B","#,
        r#""nearSignature":{"chatId":"chatcmpl-123","kind":"provider_tee","requestHash":"reqhash","responseHash":"resphash","signingAddress":"0xAbC","signingAlgo":"ecdsa","verified":true},"#,
        r#""outgoingTextSHA256":"448775f3c2fe7a47976d2aa422de1fee9db0fd3fe2c7507c3e7f010d858ff4e4","priorTurnCount":1,"providerName":"NEAR TEE","#,
        r#""receiptID":"11111111-2222-3333-4444-55555555AAAA","replacedKinds":["EMAIL","PERSON"],"replacementCount":2,"restoredPlaceholderCount":2,"#,
        r#""rewrittenLocally":false,"sentAt":"2026-12-05T20:00:00Z","spendingDetail":"Billed to your NEAR AI account.","spendingMethod":"NEAR API key","transport":"Tor"}],"#,
        r#""exportedAt":"2026-12-05T20:01:00Z","schemaVersion":1,"#,
        r#""teeAttestation":{"checkedAt":"2026-12-05T19:59:00Z","isHybridPostQuantumTLS":true,"modelID":"Qwen/Qwen3.8-27B","tlsKeyExchange":"X25519MLKEM768","tlsProtocol":"TLSv1.3"}}"#,
    );
    const FIXTURE_DIGEST: &str = "8bd3c3aa843e53c8a692a3e0174e1849060517d20a2166dc340e03a6f8799c29";

    #[test]
    fn receipt_digest_matches_the_hand_derived_canonical_bytes() {
        assert_eq!(sha256_hex(b"Email [EMAIL 1] about [PERSON 1]"), "448775f3c2fe7a47976d2aa422de1fee9db0fd3fe2c7507c3e7f010d858ff4e4");
        assert_eq!(sha256_hex(FIXTURE_CANONICAL.as_bytes()), FIXTURE_DIGEST);
        let saved = fixture_bundle();
        assert_eq!((saved.digest.as_str(), saved.entry_count), (FIXTURE_DIGEST, 1));
        let bundle: ReceiptBundle = serde_json::from_slice(&saved.bytes).unwrap();
        assert_eq!((bundle.bundle_sha256.as_str(), bundle.redaction_policy.as_str()), (FIXTURE_DIGEST, cloak_core::REDACTION_POLICY));
        assert_eq!(bundle.recompute_digest().unwrap(), FIXTURE_DIGEST);
        assert_eq!(check_receipt_bytes(&saved.bytes), ReceiptCheck::Intact { entry_count: 1, release: "0.6.4".into(), bundle_sha256: FIXTURE_DIGEST.into() });
    }

    #[test]
    fn receipt_file_never_holds_the_message() {
        let text = String::from_utf8(fixture_bundle().bytes).unwrap();
        assert!(!text.contains("Email [EMAIL 1]") && !text.contains("[PERSON 1]"));
    }

    #[test]
    fn receipts_are_saved_newest_first() {
        let older = receipt_entry_from_sent(&sent("11111111-2222-3333-4444-555555555555", "2026-12-05T19:00:00Z", 0), None, 0).unwrap();
        let newer = receipt_entry_from_sent(&sent("22222222-2222-3333-4444-555555555555", "2026-12-05T20:00:00Z", 0), None, 0).unwrap();
        let saved = receipt_bundle(vec![older.clone(), newer.clone()], windows_build_posture("0.6.4".into(), "Private Cloud", None), None, Utc::now()).unwrap();
        assert_eq!(serde_json::from_slice::<ReceiptBundle>(&saved.bytes).unwrap().entries, vec![newer, older]);
    }

    #[test]
    fn a_changed_receipt_file_is_refused() {
        let text = String::from_utf8(fixture_bundle().bytes).unwrap();
        for (from, to) in [
            ("\"replacementCount\" : 2", "\"replacementCount\" : 1"),
            ("\"transport\" : \"Tor\"", "\"transport\" : \"Direct HTTPS\""),
            ("\"exportedAt\" : \"2026-12-05T20:01:00Z\"", "\"exportedAt\" : \"2026-12-05T20:01:01Z\""),
            ("\"isHybridPostQuantumTLS\" : true", "\"isHybridPostQuantumTLS\" : false"),
            (FIXTURE_DIGEST, "0bd3c3aa843e53c8a692a3e0174e1849060517d20a2166dc340e03a6f8799c29"),
        ] {
            assert!(text.contains(from), "{from}");
            assert_eq!(check_receipt_bytes(text.replace(from, to).as_bytes()), ReceiptCheck::Altered, "{from}");
        }
    }

    const MAC_FILE: &str = r##"{
  "build" : {
    "appleCDHash" : "e8d1d885569167f2fcd6e93217f4d66f3e9cf35d",
    "appleTeamID" : "367G3Z7G3J",
    "binarySHA256" : "6c83abc132644423c307d9a2da938e8e21603067083ee83351ce4f78268cc8ed",
    "pqKeyFingerprint" : "f00d",
    "release" : "0.6.11",
    "securityProfile" : "All modes"
  },
  "bundleSHA256" : "4ae8493b16e0d5e159e180c061d5dcfb6d61879df0e998e4f0a4c201791da108",
  "entries" : [
    {
      "degradedNotice" : "Neural PII detector unavailable; pattern masking only.",
      "destination" : "NEAR AI · deepseek-ai/DeepSeek-V3.1",
      "modelName" : "deepseek-ai/DeepSeek-V3.1",
      "nearSignature" : {
        "chatId" : "chatcmpl-9",
        "kind" : "gateway",
        "requestHash" : "aa",
        "responseHash" : "bb",
        "signingAddress" : "0x1234abcd",
        "signingAlgo" : "ecdsa",
        "verified" : true
      },
      "outgoingTextSHA256" : "b68919aff001d8366249403a2544fba2d833084f1ad22839b6310aadacb6a138",
      "priorTurnCount" : 4,
      "providerName" : "NEAR AI",
      "receiptID" : "C0FFEE00-1234-4ABC-8DEF-001122334455",
      "replacedKinds" : [
        "EMAIL",
        "PERSON"
      ],
      "replacementCount" : 3,
      "restoredPlaceholderCount" : 1,
      "rewrittenLocally" : true,
      "sentAt" : "2026-12-05T23:40:12Z",
      "spendingDetail" : "Billed to your configured NEAR AI account.",
      "spendingMethod" : "NEAR API key",
      "transport" : "Tor · hardware-attested NEAR enclave · \"E2EE\" \\ v4/x\nline\ttab \u0001 \b\f\r\u000b\u001b\u001f{DEL}{LS} é 🔒"
    },
    {
      "destination" : "Venice AI · venice-uncensored",
      "modelName" : "venice-uncensored",
      "outgoingTextSHA256" : "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
      "priorTurnCount" : 0,
      "providerName" : "Venice AI",
      "receiptID" : "0BADF00D-0000-4000-8000-00000000BEEF",
      "replacedKinds" : [

      ],
      "replacementCount" : 0,
      "restoredPlaceholderCount" : 0,
      "rewrittenLocally" : false,
      "sentAt" : "2026-12-05T23:01:00Z",
      "spendingDetail" : "Billed to your configured Venice key.",
      "spendingMethod" : "Venice API key",
      "transport" : "Direct HTTPS · Venice AI"
    }
  ],
  "exportedAt" : "2026-12-05T23:48:14Z",
  "redactionPolicy" : "Redacted audit metadata only: raw PII originals, secrets, and plaintext prompts are omitted.",
  "schemaVersion" : 1,
  "teeAttestation" : {
    "checkedAt" : "2026-12-05T23:39:00Z",
    "isHybridPostQuantumTLS" : true,
    "modelID" : "deepseek-ai/DeepSeek-V3.1",
    "tlsKeyExchange" : "X25519MLKEM768",
    "tlsProtocol" : "TLSv1.3"
  }
}"##;

    fn mac_file() -> String { MAC_FILE.replace("{DEL}", "\u{7f}").replace("{LS}", "\u{2028}") }

    #[test]
    fn a_mac_receipt_file_checks_intact_and_writes_back_byte_for_byte() {
        let file = mac_file();
        assert_eq!(check_receipt_bytes(file.as_bytes()), ReceiptCheck::Intact {
            entry_count: 2, release: "0.6.11".into(),
            bundle_sha256: "4ae8493b16e0d5e159e180c061d5dcfb6d61879df0e998e4f0a4c201791da108".into(),
        });
        assert_eq!(mac_pretty_json(&serde_json::from_str::<ReceiptBundle>(&file).unwrap()).unwrap(), file.as_bytes());
    }

    #[test]
    fn mac_0613_receipt_file_with_usage_checks_intact_and_detects_tampering() {
        let mut bundle: ReceiptBundle = serde_json::from_str(&mac_file()).unwrap();
        bundle.build.release = "0.6.13".into();
        bundle.entries[0].usage = Some(TrustUsageSummary {
            compute_value_micro_usd: Some(12_500), cost_source: "reported".into(), diem_credits_micro_usd: Some(12_500),
            eth_spent_gwei: None, funding_kind: "account_credit".into(), note: "Reported by Venice API key.".into(),
            rail_label: Some("Venice account — DIEM / credits".into()), status: "settled".into(), usd_credits_micro_usd: Some(250),
        });
        bundle.bundle_sha256 = bundle.recompute_digest().unwrap();
        let pretty = mac_pretty_json(&bundle).unwrap();
        let text = String::from_utf8(pretty.clone()).unwrap();
        assert_eq!(check_receipt_bytes(&pretty), ReceiptCheck::Intact { entry_count: 2, release: "0.6.13".into(), bundle_sha256: bundle.bundle_sha256.clone() });
        let decoded: ReceiptBundle = serde_json::from_slice(&pretty).unwrap();
        assert_eq!(mac_pretty_json(&decoded).unwrap(), pretty);
        assert_eq!(check_receipt_bytes(text.replace("\"diemCreditsMicroUSD\" : 12500", "\"diemCreditsMicroUSD\" : 12501").as_bytes()), ReceiptCheck::Altered);
        let summary = format_usage_totals(&decoded.usage_totals()).expect("usage summary");
        assert!(summary.contains("DIEM") && summary.contains("credits") && summary.contains("compute"), "{summary}");
    }

    #[test]
    fn build_turn_usage_records_reported_venice_cost_and_never_fabricates_zero() {
        let reported = VeniceCost { diem: Some(0.014), usd: Some(0.0005) };
        let key_usage = build_turn_usage(DoorRoute::Venice, VenicePays::Key, Some(&reported), false);
        assert_eq!((key_usage.funding_kind.as_str(), key_usage.cost_source.as_str(), key_usage.status.as_str()), ("account_credit", "reported", "settled"));
        assert_eq!((key_usage.diem_credits_micro_usd, key_usage.usd_credits_micro_usd, key_usage.compute_value_micro_usd), (Some(14_000), Some(500), Some(14_500)));

        let missing = build_turn_usage(DoorRoute::Venice, VenicePays::Key, None, false);
        assert_eq!((missing.status.as_str(), missing.cost_source.as_str(), missing.compute_value_micro_usd), ("unresolved", "unknown", None));
        let failed = build_turn_usage(DoorRoute::Venice, VenicePays::Wallet, Some(&reported), true);
        assert_eq!((failed.funding_kind.as_str(), failed.status.as_str(), failed.compute_value_micro_usd), ("wallet_payment", "unresolved", None));

        let entry = receipt_entry_from_sent_with_usage(&sent("11111111-2222-3333-4444-55555555aaaa", "2026-12-06T12:00:00Z", 1), None, 1, Some(key_usage)).unwrap();
        let saved = receipt_bundle(vec![entry], windows_build_posture("0.7.1".into(), "Cloud allowed", None), None, at("2026-12-06T12:01:00Z")).unwrap();
        assert!(matches!(check_receipt_bytes(&saved.bytes), ReceiptCheck::Intact { entry_count: 1, .. }));
    }

    #[test]
    fn hostile_receipt_files_are_refused_without_a_panic() {
        let file = mac_file();
        let deep = "[".repeat(10_000) + &"]".repeat(10_000);
        let cases: Vec<Vec<u8>> = vec![
            Vec::new(), b"null".to_vec(), b"[]".to_vec(), b"\"receipt\"".to_vec(), vec![0xff, 0xfe, 0x7b],
            file.replacen("\"build\" : {", &format!("\"build\" : {deep}, \"was\" : {{"), 1).into_bytes(),
            file.replace("\"priorTurnCount\" : 4", "\"priorTurnCount\" : 99999999999999999999").into_bytes(),
            file.replace("\"priorTurnCount\" : 4", "\"priorTurnCount\" : 4.5").into_bytes(),
            file.replace("\"schemaVersion\" : 1", "\"schemaVersion\" : \"1\"").into_bytes(),
            file.replace("\"verified\" : true", "\"verified\" : \"yes\"").into_bytes(),
            file.replace("\"sentAt\" : \"2026-12-05T23:01:00Z\"", "\"sentAt\" : \"2026-12-05T23:01:00.5Z\"").into_bytes(),
            file.replace("\"sentAt\" : \"2026-12-05T23:01:00Z\"", "\"sentAt\" : \"2026-13-05T23:01:00Z\"").into_bytes(),
            file.replace("\"receiptID\" : \"0BADF00D-0000-4000-8000-00000000BEEF\"", "\"receiptID\" : \"0BADF00D000040008000-00000000BEEF\"").into_bytes(),
            file.replace("\"release\" : \"0.6.11\",", "\"release\" : \"0.6.11\", \"release\" : \"9\",").into_bytes(),
            file.replace("\"bundleSHA256\" : \"4ae8", "\"bundleSHA256\" : null, \"x\" : \"").into_bytes(),
        ];
        for case in cases { assert_eq!(check_receipt_bytes(&case), ReceiptCheck::Unreadable); }
        assert_eq!(check_receipt_bytes(file.replace("\"schemaVersion\" : 1", "\"schemaVersion\" : 2").as_bytes()), ReceiptCheck::Unsupported);
        let extra = file.replacen("{\n", &format!("{{\n  \"extra\" : {deep},\n"), 1);
        assert!(matches!(check_receipt_bytes(extra.as_bytes()), ReceiptCheck::Intact { .. }));
    }

    #[test]
    fn a_receipt_number_is_read_back_in_capitals() {
        let lowercase = mac_file().replace("C0FFEE00-1234-4ABC-8DEF-001122334455", "c0ffee00-1234-4abc-8def-001122334455");
        let mut value: serde_json::Value = serde_json::from_str(&lowercase).unwrap();
        let mut payload = value.as_object().unwrap().clone();
        payload.remove("redactionPolicy");
        payload.remove("bundleSHA256");
        value["bundleSHA256"] = serde_json::Value::String(sha256_hex(&serde_json::to_vec(&payload).unwrap()));
        assert_eq!(check_receipt_bytes(&serde_json::to_vec(&value).unwrap()), ReceiptCheck::Altered);
    }

    #[test]
    fn receipt_files_over_the_cap_are_not_read() {
        assert_eq!(read_capped(&[7u8; 10][..], 10).unwrap(), Some(vec![7u8; 10]));
        assert_eq!(read_capped(&[7u8; 11][..], 10).unwrap(), None);
    }

    #[test]
    fn checks_pass_stop_and_clear_as_on_the_mac() {
        let state = TrustState::default();
        state.check_passed("a", &proof(1_796_500_740), true);
        state.check_passed("b", &proof(1_796_500_000), false);
        assert_eq!(state.view("a").0.map(|c| c.via_tor), Some(true));
        state.check_stopped("a", "attestation_failed");
        let (check, stop, _) = state.view("a");
        assert_eq!((check, stop), (None, Some(stop_reason("attestation_failed"))));
        assert!(state.view("b").0.is_some());
        state.check_passed("a", &proof(1_796_500_800), true);
        assert_eq!(state.view("a").1, None);
        state.check_stopped("a", "near_unreachable");
        state.clear_checks();
        let (a, stop, _) = state.view("a");
        assert_eq!((a, stop, state.view("b").0), (None, None, None));
    }

    #[test]
    fn a_failed_lock_keeps_the_check_that_passed() {
        let state = TrustState::default();
        state.check_passed("a", &proof(1_796_500_740), true);
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { let _held = state.session(); panic!("boom"); })).is_err());
        assert!(state.session.is_poisoned() && state.view("a").0.is_some());
        state.check_passed("b", &proof(1_796_500_740), false);
        assert!(state.view("b").0.is_some());
    }

    #[test]
    fn a_turn_keeps_one_receipt() {
        let state = TrustState::default();
        let req = sent("11111111-2222-3333-4444-55555555aaaa", "2026-12-05T20:00:00Z", 2);
        state.record_receipt(receipt_entry_from_sent(&req, None, 0).unwrap());
        state.record_receipt(receipt_entry_from_sent(&req, None, 2).unwrap());
        let receipts = state.view("a").2;
        assert_eq!((receipts.len(), receipts[0].restored_placeholder_count), (1, 2));
    }

    #[test]
    fn a_chat_receipt_is_rebuilt_only_when_exact() {
        let state = TrustState::default();
        let masked = sent("11111111-2222-3333-4444-55555555aaaa", "2026-12-05T20:00:00Z", 2);
        assert!(matches!(chat_receipt(&state, &masked, None, None), Err(AppError::NotFound(_))));
        let rebuilt = chat_receipt(&state, &masked, Some(&model_signature()), Some(2)).unwrap();
        assert_eq!(rebuilt.restored_placeholder_count, 2);
        assert!(rebuilt.near_signature.is_some());
        state.record_receipt(receipt_entry_from_sent(&masked, Some(&model_signature()), 2).unwrap());
        let kept = chat_receipt(&state, &masked, None, None).unwrap();
        assert_eq!(kept.restored_placeholder_count, 2);
        assert!(kept.near_signature.is_some());
        state.remove_receipts_by_str(std::slice::from_ref(&masked.turn_id));
        assert!(matches!(chat_receipt(&state, &masked, None, None), Err(AppError::NotFound(_))));
        let plain = sent("22222222-2222-3333-4444-55555555aaaa", "2026-12-05T20:00:00Z", 0);
        assert_eq!(chat_receipt(&state, &plain, None, None).unwrap().restored_placeholder_count, 0);
        assert!(matches!(chat_receipt(&state, &sent("not-a-turn", "2026-12-05T20:00:00Z", 0), None, None), Err(AppError::InvalidInput(_))));
    }

    #[test]
    fn signatures_map_to_the_mac_kinds() {
        let s = signature_summary(&model_signature());
        assert_eq!((s.kind.as_str(), s.verified), ("provider_tee", true));
        let NearSignatureDto::ModelVerified(signed) = model_signature() else { unreachable!() };
        let gw = signature_summary(&NearSignatureDto::GatewayVerified(signed));
        assert_eq!((gw.kind.as_str(), gw.verified), ("gateway", true));
        let unavail = signature_summary(&NearSignatureDto::Unavailable { completion: Some("chatcmpl-1".into()) });
        assert_eq!((unavail.kind.as_str(), unavail.verified, unavail.chat_id.as_deref()), ("unverified", false, Some("chatcmpl-1")));
        for b in [NearSignatureDto::InvalidBlocked, NearSignatureDto::UnavailableBlocked] {
            let s = signature_summary(&b);
            assert_eq!((s.verified, s.chat_id), (false, None));
        }
    }

    #[test]
    fn stops_that_end_a_check() {
        for c in ["attestation_failed", "near_unreachable", "near_sidecar_missing", "near_sidecar_io", "invalid_upstream_response"] { assert!(stop_drops_check(c), "{c}"); }
        for c in ["near_failed", "near_unauthorized", "insufficient_funds", "rate_limited", "invalid_request_error"] { assert!(!stop_drops_check(c), "{c}"); }
    }

    #[test]
    fn deposit_expiry_is_read_from_the_wallet_note() {
        use serde_json::json;
        assert_eq!(expiry_from_view(json!({"wallet": {"has_note": false, "pending_request": false}})), ExpiryDto::NoDeposit);
        assert_eq!(
            expiry_from_view(json!({"wallet": {"has_note": true, "note": {"note_id": 1, "expiry_ts": 1_795_000_000}}})),
            ExpiryDto::Deposit { expires_at: DateTime::from_timestamp(1_795_000_000, 0).unwrap() }
        );
        for u in [json!({}), json!({"wallet": "x"}), json!({"wallet": {"note": {"expiry_ts": "soon"}}}), json!({"wallet": {"note": {"expiry_ts": i64::MAX}}})] {
            assert!(matches!(expiry_from_view(u), ExpiryDto::Unreadable { .. }));
        }
    }

    #[test]
    fn authenticode_statuses_map_to_signature_states() {
        let read = |st: &str| authenticode_signature(&format!(r#"{{"status":"{st}","message":"","subject":" CN=Regents ","thumbprint":"AB12"}}"#));
        assert_eq!((read("Valid").status, read("Valid").signer.as_deref()), (SignatureStatus::Signed, Some("CN=Regents")));
        assert_eq!(read("NotSigned").status, SignatureStatus::Unsigned);
        assert_eq!(read("HashMismatch").status, SignatureStatus::Altered);
        assert_eq!(read("NotTrusted").status, SignatureStatus::Untrusted);
        assert_eq!(read("UnknownError").status, SignatureStatus::Unverified);
        assert_eq!(authenticode_signature("not json").status, SignatureStatus::Unverified);
        let nulls = authenticode_signature(r#"{"status":"NotSigned","message":null,"subject":null,"thumbprint":null}"#);
        assert_eq!((nulls.signer, nulls.thumbprint), (None, None));
    }

    #[test]
    fn the_update_key_id_comes_from_the_key_itself() {
        let config: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let pubkey = config["plugins"]["updater"]["pubkey"].as_str().unwrap();
        let text = String::from_utf8(base64_decode(pubkey).unwrap()).unwrap();
        let commented = text.lines().next().unwrap().rsplit(' ').next().unwrap();
        assert_eq!(minisign_key_id(pubkey).as_deref(), Some(commented));
        assert_eq!((minisign_key_id("bm90IGEga2V5"), base64_decode("aGk="), base64_decode("a$")), (None, Some(b"hi".to_vec()), None));
    }

    #[test]
    fn powershell_literals_expand_nothing() {
        assert_eq!(powershell_literal("C:\\Users\\O'Brien\u{2019}s $HOME\\Cloak.exe"), "'C:\\Users\\O''Brien\u{2019}\u{2019}s $HOME\\Cloak.exe'");
    }

    #[test]
    fn linux_verification_commands_quote_safely_and_use_sha256sum() {
        let cmds = linux_verification_commands("0.9.4", Path::new("/opt/O'Brien/regents-cloak"));
        assert_eq!(cmds.len(), 3);
        assert_eq!(cmds[0].command, "sha256sum '/opt/O'\\''Brien/regents-cloak'");
        assert!(cmds[1].command.contains("dpkg -V") && cmds[1].command.contains("rpm -V"));
        assert!(cmds[2].command.contains("0.9.4"));
    }

    #[test]
    fn test_alert_answers_map_to_outcomes() {
        assert!(toast_outcome("Accepted").ok);
        for r in ["DisabledForApplication", "DisabledForUser", "DisabledByGroupPolicy", "DisabledByManifest", "Error: Element not found.", ""] {
            assert!(!toast_outcome(r).ok, "{r}");
        }
    }

    #[test]
    fn hardware_details_carry_the_check_time() {
        assert_eq!(PassedCheck { proof: proof(1_796_500_740), via_tor: true }.details().map(|d| d.checked_at), Some(at("2026-12-05T19:59:00Z")));
        let far = PassedCheck { proof: proof(u64::MAX), via_tor: true };
        assert!(far.details().is_none() && far.attestation("m").is_none());
    }
}
