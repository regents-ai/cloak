//! Trust & Proofs on Windows/Linux: NEAR hardware checks, release facts,
//! zkAPI deposit expiry, and redacted cloud Chat receipts in the Mac's exact receipt format.

use std::{collections::{HashMap, VecDeque}, path::Path, sync::{Arc, Mutex, MutexGuard, PoisonError}};
use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
use chrono::{DateTime, Utc};
use cloak_core::{
    CloakConfig, FormalVerificationCatalog, MAX_RECEIPT_FILE_BYTES, ProofFreshness, ReceiptBundle, ReceiptBundleCheck, ReceiptId, ReceiptTime,
    TrustAttestationSummary as AttestationSummary, TrustBuildPosture as BuildPosture, TrustPhalaSummary,
    TrustReceiptEntry as ReceiptEntry, TrustSignatureSummary as SignatureSummary, TrustUsageSummary, formal_verification_catalog, format_diem,
    format_micro_usd, read_capped, sha256_file_hex, sha256_hex, verify_receipt_bundle_bytes,
};
use cloak_door::{NearAttestationProof, PhalaProof, PhalaReceipt, VeniceCost, locate_near_sidecar};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use crate::contract::{DoorRoute, NearSignatureDto, NearSignedDto, SecurityProfile, SentRequestDto, VenicePays};
use crate::{AppError, CloakRuntime, DEFAULT_NEAR_MODEL, platform_io};

const MAX_CRYPTO_SESSIONS: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)] pub struct PassedCheck { proof: NearAttestationProof, via_tor: bool }
impl PassedCheck {
    fn checked_at(&self) -> Option<DateTime<Utc>> { DateTime::from_timestamp(i64::try_from(self.proof.passed_at).ok()?, 0) }
    fn attestation(&self, model: &str) -> Option<AttestationSummary> {
        Some(AttestationSummary { checked_at: ReceiptTime::new(self.checked_at()?), is_hybrid_post_quantum_tls: self.proof.hybrid_pqc, model_id: model.into(), tls_key_exchange: self.proof.tls_key_exchange.clone(), tls_protocol: self.proof.tls_protocol.clone() })
    }
    fn details(&self) -> Option<HardwareCheckDto> {
        Some(HardwareCheckDto { checked_at: self.checked_at()?, model_servers: self.proof.model_servers, gpus: self.proof.gpus, tls_protocol: self.proof.tls_protocol.clone(), tls_cipher_suite: self.proof.tls_cipher_suite.clone(), tls_key_exchange: self.proof.tls_key_exchange.clone(), post_quantum: self.proof.hybrid_pqc, via_tor: self.via_tor })
    }
}

#[derive(Debug, Default)] struct TrustSession { checks: HashMap<String, PassedCheck>, check_stops: HashMap<String, &'static str>, receipts: Vec<ReceiptEntry>, sessions: VecDeque<CryptoSessionDto> }
#[derive(Debug, Default)] pub struct TrustState { session: Mutex<TrustSession>, release: tokio::sync::Mutex<Option<ReleaseDto>> }
impl TrustState {
    fn session(&self) -> MutexGuard<'_, TrustSession> { self.session.lock().unwrap_or_else(PoisonError::into_inner) }
    pub fn check_passed(&self, model: &str, proof: &NearAttestationProof, via_tor: bool) {
        let mut s = self.session();
        s.checks.insert(model.into(), PassedCheck { proof: proof.clone(), via_tor });
        s.check_stops.remove(model);
        if let Some(kex) = &proof.tls_key_exchange {
            s.sessions.push_front(CryptoSessionDto { recorded_at: Utc::now(), via_tor, tls_key_exchange: kex.clone(), tls_protocol: proof.tls_protocol.clone().unwrap_or_else(|| "TLS".into()) });
            s.sessions.truncate(MAX_CRYPTO_SESSIONS);
        }
    }
    fn sessions(&self) -> Vec<CryptoSessionDto> { self.session().sessions.iter().cloned().collect() }
    pub fn check_stopped(&self, model: &str, code: &str) { let mut s = self.session(); s.checks.remove(model); s.check_stops.insert(model.into(), stop_reason(code)); }
    pub fn clear_checks(&self) { let mut s = self.session(); s.checks.clear(); s.check_stops.clear(); }
    pub fn record_receipt(&self, entry: ReceiptEntry) { let mut s = self.session(); s.receipts.retain(|k| k.receipt_id != entry.receipt_id); s.receipts.push(entry); }
    pub fn remove_receipts_by_str(&self, raw_ids: &[String]) {
        let parsed: Vec<ReceiptId> = raw_ids.iter().filter_map(|s| ReceiptId::parse(s)).collect();
        if !parsed.is_empty() { self.session().receipts.retain(|k| !parsed.contains(&k.receipt_id)); }
    }
    fn receipt(&self, id: ReceiptId) -> Option<ReceiptEntry> { self.session().receipts.iter().find(|k| k.receipt_id == id).cloned() }
    fn view(&self, model: &str) -> (Option<PassedCheck>, Option<&'static str>, Vec<ReceiptEntry>) { let s = self.session(); (s.checks.get(model).cloned(), s.check_stops.get(model).copied(), s.receipts.clone()) }
    async fn release_facts_cached(&self, app: &AppHandle) -> ReleaseDto {
        let mut slot = self.release.lock().await;
        if let Some(cached) = slot.as_ref() { return cached.clone(); }
        let fresh = release_facts(app).await;
        if fresh.signature.status != SignatureStatus::Unverified && fresh.binary_sha256.is_some() { *slot = Some(fresh.clone()); }
        fresh
    }
}

fn known_stop_reason(code: &str) -> Option<&'static str> {
    Some(match code {
        "attestation_failed" => "NEAR's hardware proof didn't pass Cloak's check.",
        "near_unreachable" => "Cloak couldn't reach NEAR to check its hardware.",
        "near_timed_out" => "NEAR didn't answer the hardware check in time.",
        "near_sidecar_missing" => "The part of Cloak that checks NEAR is missing. Reinstall Cloak.",
        "near_sidecar_changed" => "The part of Cloak that checks NEAR has changed. Reinstall Cloak.",
        "near_sidecar_spawn_failed" | "near_sidecar_io" | "near_sidecar_empty" | "invalid_upstream_response" =>
            "The part of Cloak that checks NEAR stopped before it finished.",
        _ => return None,
    })
}
pub fn stop_drops_check(code: &str) -> bool { known_stop_reason(code).is_some() }
fn stop_reason(code: &str) -> &'static str { known_stop_reason(code).unwrap_or("The last hardware check didn't finish.") }

fn windows_build_posture(release: String, security_profile: &str, binary_sha256: Option<String>) -> BuildPosture {
    BuildPosture { apple_cd_hash: None, apple_team_id: None, binary_sha256, pq_key_fingerprint: None, release, security_profile: security_profile.into() }
}
fn signature_summary(signature: &NearSignatureDto) -> SignatureSummary {
    let verified = |kind: &str, s: &NearSignedDto| SignatureSummary {
        chat_id: Some(s.completion.clone()), kind: kind.into(), request_hash: Some(s.request_hash.clone()),
        response_hash: Some(s.response_hash.clone()), signing_address: Some(s.signer_key.clone()), signing_algo: Some(s.algorithm.clone()), verified: true,
    };
    let unverified = |chat_id| SignatureSummary { chat_id, kind: "unverified".into(), request_hash: None, response_hash: None, signing_address: None, signing_algo: None, verified: false };
    match signature {
        NearSignatureDto::ModelVerified(s) => verified("provider_tee", s),
        NearSignatureDto::GatewayVerified(s) => verified("gateway", s),
        NearSignatureDto::Unavailable { completion } => unverified(completion.clone()),
        NearSignatureDto::InvalidBlocked | NearSignatureDto::UnavailableBlocked => unverified(None),
    }
}
pub fn phala_summary(proof: &PhalaProof, receipt: &PhalaReceipt) -> Option<TrustPhalaSummary> {
    let passed_at = DateTime::from_timestamp(i64::try_from(proof.passed_at).ok()?, 0)?;
    let served_at = DateTime::from_timestamp(i64::try_from(receipt.served_at).ok()?, 0)?;
    Some(TrustPhalaSummary {
        app_id: proof.app_id.clone(),
        compose_sha256: proof.compose_sha256.clone(),
        key_id: receipt.key_id.clone(),
        keyset_digest: proof.keyset_digest.clone(),
        passed_at: ReceiptTime::new(passed_at),
        receipt_id: receipt.id.clone(),
        repo_commit: proof.repo_commit.clone(),
        repo_url: proof.repo_url.clone(),
        request_sha256: receipt.request_sha256.clone(),
        response_sha256: receipt.response_sha256.clone(),
        served_at: ReceiptTime::new(served_at),
        tls_key_exchange: proof.tls_key_exchange.clone(),
        tls_protocol: proof.tls_protocol.clone(),
        upstream_hosts: receipt.upstream.iter().map(|u| u.host.clone()).collect(),
    })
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
    replaced_kinds.sort(); replaced_kinds.dedup();
    Ok(ReceiptEntry {
        degraded_notice: None, destination: sent.destination.clone(), model_name: sent.model.clone(),
        near_signature: signature.map(signature_summary), observation_bounds: None, outgoing_text_sha256: sha256_hex(sent.message.as_bytes()),
        phala: None, prior_turn_count: i64::from(sent.earlier_messages / 2), provider_evidence_note: None, provider_name: sent.route.display_name().into(),
        receipt_id, replaced_kinds, replacement_count: i64::from(sent.masked_count),
        restored_placeholder_count: i64::from(restored), rewritten_locally: sent.rewritten_locally, sent_at,
        spending_detail: sent.spending_detail.clone(), spending_method: sent.spending_method.clone(),
        transport: if sent.via_tor { "Tor" } else { "Direct HTTPS" }.into(), usage,
    })
}
pub fn build_turn_usage(route: DoorRoute, venice_pays: VenicePays, venice_cost: Option<&VeniceCost>, failed_or_stopped: bool) -> TrustUsageSummary {
    let usage = |funding: &str, rail: &str, status: &str, src: &str, note: &str, comp, diem, usd| TrustUsageSummary {
        compute_value_micro_usd: comp, cost_source: src.into(), diem_credits_micro_usd: diem, eth_spent_gwei: None,
        funding_kind: funding.into(), note: note.into(), rail_label: Some(rail.into()), status: status.into(), usd_credits_micro_usd: usd,
    };
    let unresolved = |f, r, ok, fail| usage(f, r, "unresolved", "unknown", if failed_or_stopped { fail } else { ok }, None, None, None);
    match route {
        DoorRoute::Venice => {
            let (f, r, rep) = match venice_pays {
                VenicePays::Key => ("account_credit", "Venice account — DIEM / credits", "Reported by Venice API key."),
                VenicePays::Wallet => ("wallet_payment", "Base USDC wallet (Venice x402)", "Reported by Venice wallet payment."),
            };
            if !failed_or_stopped && let Some(c) = venice_cost && c.has_reported_component() {
                return usage(f, r, "settled", "reported", rep, c.total_compute_micro_usd(), c.diem_micro_units(), c.usd_micro_units());
            }
            unresolved(f, r, "Venice omitted usage cost in this response.", "Turn stopped or failed before Venice reported usage.")
        }
        DoorRoute::Near => unresolved("account_credit", "NEAR AI account (API key)", "Billed to your NEAR AI account; per-turn USD cost was not returned.", "Turn stopped or failed before NEAR AI completed."),
        DoorRoute::Phala => unresolved("account_credit", "Phala account (API key)", "Billed to your Phala account balance; per-turn USD cost was not returned.", "Turn stopped or failed before Phala completed."),
        DoorRoute::Pearl => unresolved("account_credit", "Pearl prepaid USD balance (API key)", "Billed to your Pearl prepaid USD balance (hard HTTP 402 when exhausted).", "Turn stopped or failed before Pearl completed."),
        DoorRoute::Blackthorn => unresolved(
            "account_credit",
            "Arcium Blackthorn portal credits (API key)",
            concat!(
                "Billed to your Arcium Blackthorn credits via encrypted ",
                "GPU-CC/MPC session (hard HTTP 402 when exhausted)."
            ),
            "Turn stopped or failed before Arcium Blackthorn completed.",
        ),
        DoorRoute::Gray => unresolved(
            "account_credit",
            "Gray.ai gCREDIT (MegaETH)",
            concat!(
                "Billed in gCREDIT (1 gCREDIT = $1.00 USD on MegaETH); ",
                "verify x-receipt-id with gray-lane-verify."
            ),
            "Turn stopped or failed before Gray.ai completed.",
        ),
        DoorRoute::BoundlessX402 => usage("wallet_payment", "Boundless Base USDC", "unresolved", "unknown",
            crate::BOUNDLESS_BASE_UNAVAILABLE, None, None, None),
        DoorRoute::BoundlessKey => unresolved(
            "account_credit",
            "Boundless API key",
            "Billed to your Boundless account.",
            "Turn stopped or failed before Boundless completed.",
        ),
        DoorRoute::Tempo => unresolved("wallet_payment", "Tempo USDC.e wallet (Boundless)", "Paid from your Tempo USDC.e channel.", "Turn stopped or failed before Boundless settled."),
        DoorRoute::Surplus => unresolved("wallet_payment", "Surplus Intelligence (Base USDC / API key)", "Routed through Surplus Intelligence (see per-turn routing receipt).", "Turn stopped or failed before Surplus Intelligence settled."),
        DoorRoute::Zkapi => unresolved("wallet_payment", "Ethereum ETH deposit (zkAPI)", "Deducted from your 30-day zkAPI ETH deposit.", "Turn stopped or failed before zkAPI settled."),
        DoorRoute::PrimeInference
        | DoorRoute::OpenRouter
        | DoorRoute::Engy
        | DoorRoute::DeepInfra
        | DoorRoute::AkashMl
        | DoorRoute::Dolphin
        | DoorRoute::Fireworks
        | DoorRoute::Lutheos
        | DoorRoute::Morph
        | DoorRoute::Fluence | DoorRoute::OffRouter
        | DoorRoute::Malibu
        | DoorRoute::Chutes
        | DoorRoute::OrbioIncognito | DoorRoute::OrbioGateway =>
            unresolved("account_credit", &format!("{} account", route.display_name()), "Billed to your provider account; per-turn USD cost pending reconciliation.", "Turn stopped or failed — exact provider charge is CostPending/unresolved."),
        DoorRoute::Antseed => unresolved(
            "wallet_payment",
            "Antseed Base USDC buyer deposit (127.0.0.1:8377)",
            concat!(
                "Paid per token from your local Antseed Base USDC buyer deposit ",
                "(serving peers read prompt plaintext)."
            ),
            "Turn stopped or failed — check Antseed buyer deposit status before retrying.",
        ),
        DoorRoute::OpenGradientPrivate => unresolved("account_credit", "OpenGradient Private (OHTTP · no wallet)", "Confidential OHTTP + local RSA-PSS verified; billed to OpenGradient account.", "Turn stopped or failed before OpenGradient Private completed."),
        DoorRoute::OpenGradientVerified => unresolved("wallet_payment", "OpenGradient Verified (Base $OPG x402)", "Paid per turn in $OPG on Base via Permit2 with pinned enclave TLS & local RSA-PSS verification.", "Turn stopped or failed — check Base $OPG balance before retrying."),
        DoorRoute::Local => usage("account_credit", "Local AI", "settled", "reported", "Local inference on this PC.", Some(0), None, None),
    }
}
fn format_usage_totals(t: &cloak_core::ReceiptUsageTotals) -> Option<String> {
    if t.usage_entry_count == 0 { return None; }
    let parts: Vec<String> = [
        (t.total_diem_micro_usd > 0).then(|| format!("{} DIEM", format_diem(t.total_diem_micro_usd))),
        (t.total_usd_credits_micro_usd > 0).then(|| format!("{} credits", format_micro_usd(t.total_usd_credits_micro_usd))),
        (t.total_eth_spent_gwei > 0).then(|| format!("{:.6} ETH", t.total_eth_spent_gwei as f64 / 1_000_000_000.0)),
        (t.total_compute_value_micro_usd > 0).then(|| format!("{} compute", format_micro_usd(t.total_compute_value_micro_usd))),
        (t.unresolved_usage_count > 0).then(|| format!("{} unresolved", t.unresolved_usage_count)),
    ].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[derive(Debug)] struct SavedReceipts { bytes: Vec<u8>, digest: String, entry_count: usize }
fn receipt_bundle(entries: Vec<ReceiptEntry>, build: BuildPosture, att: Option<AttestationSummary>, exported_at: DateTime<Utc>) -> serde_json::Result<SavedReceipts> {
    let b = ReceiptBundle::build(entries, build, att, exported_at)?;
    Ok(SavedReceipts { bytes: b.to_mac_pretty_json()?, digest: b.bundle_sha256, entry_count: b.entries.len() })
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)] #[serde(tag = "outcome", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ReceiptCheck { Intact { entry_count: usize, release: String, bundle_sha256: String }, Altered, Unsupported, Unreadable, TooLarge }
fn map_bundle_check(check: ReceiptBundleCheck) -> (ReceiptCheck, Option<String>, bool, String) {
    let (signed, honesty) = (check.is_cryptographically_signed(), check.honesty_summary().to_string());
    let (mapped, usage) = match check {
        ReceiptBundleCheck::Intact { entry_count, release, bundle_sha256, usage_totals, .. } => (ReceiptCheck::Intact { entry_count, release, bundle_sha256 }, format_usage_totals(&usage_totals)),
        ReceiptBundleCheck::Altered => (ReceiptCheck::Altered, None), ReceiptBundleCheck::Unsupported { .. } => (ReceiptCheck::Unsupported, None),
        ReceiptBundleCheck::Unreadable => (ReceiptCheck::Unreadable, None), ReceiptBundleCheck::TooLarge => (ReceiptCheck::TooLarge, None),
    };
    (mapped, usage, signed, honesty)
}
fn check_receipt_file_with_usage(path: &Path) -> (ReceiptCheck, Option<String>, bool, String) {
    match std::fs::File::open(path).and_then(|file| read_capped(file, MAX_RECEIPT_FILE_BYTES)) {
        Ok(Some(bytes)) => map_bundle_check(verify_receipt_bundle_bytes(&bytes)),
        Ok(None) => map_bundle_check(ReceiptBundleCheck::TooLarge),
        Err(_) => map_bundle_check(ReceiptBundleCheck::Unreadable),
    }
}
fn chat_receipt(state: &TrustState, request: &SentRequestDto, signature: Option<&NearSignatureDto>, restored_count: Option<u32>) -> Result<ReceiptEntry, AppError> {
    let id = ReceiptId::parse(&request.turn_id).ok_or_else(|| AppError::InvalidInput("Cloak couldn't read this turn's details.".into()))?;
    if let Some(kept) = state.receipt(id) { return Ok(kept); }
    if let Some(restored) = restored_count { return receipt_entry_from_sent(request, signature, restored); }
    if request.masked_count > 0 { return Err(AppError::NotFound("Cloak can't rebuild this receipt after a restart, because it no longer knows how many masked details came back in the reply.".into())); }
    receipt_entry_from_sent(request, signature, 0)
}

// Screen DTOs
camel_struct!(@ser pub struct HardwareCheckDto {
    checked_at: DateTime<Utc>, model_servers: usize, gpus: usize,
    tls_protocol: Option<String>, tls_cipher_suite: Option<String>, tls_key_exchange: Option<String>, post_quantum: bool, via_tor: bool,
});
camel_struct!(@ser_eq pub struct CryptoSessionDto { recorded_at: DateTime<Utc>, via_tor: bool, tls_protocol: String, tls_key_exchange: String });
camel_struct!(@ser pub struct HardwareDto {
    allows_near: bool, offline_session_enforced: bool, model: String, near_tor: bool, tor_running: bool, helper_installed: bool,
    require_signature: bool, freshness: ProofFreshness, check: Option<HardwareCheckDto>, check_stop: Option<&'static str>, sessions: Vec<CryptoSessionDto>,
});
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)] #[serde(rename_all = "camelCase")]
pub enum SignatureStatus { Signed, Unsigned, Altered, Untrusted, Unverified }
camel_struct!(@ser_eq pub struct CodeSignatureDto { status: SignatureStatus, detail: String, signer: Option<String>, thumbprint: Option<String> });
impl CodeSignatureDto { fn unverified(detail: String) -> Self { Self { status: SignatureStatus::Unverified, detail, signer: None, thumbprint: None } } }
camel_struct!(@ser pub struct VerificationCommandDto { label: &'static str, command: String });
camel_struct!(@ser pub struct ReleaseDto {
    version: String, binary_sha256: Option<String>, signature: CodeSignatureDto, update_key_id: Option<String>, commands: Vec<VerificationCommandDto>,
});
#[derive(Debug, Clone, PartialEq, Eq, Serialize)] #[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ExpiryDto { Off, NotRunning, NoDeposit, Deposit { expires_at: DateTime<Utc> }, Unreadable { reason: String } }
camel_struct!(@ser pub struct TrustProofsSnapshotDto {
    profile: SecurityProfile, hardware: HardwareDto, release: ReleaseDto,
    expiry: ExpiryDto, expiry_care: crate::expiry_care::ExpiryCareDto, receipts: Vec<ReceiptEntry>,
    formal_catalog: FormalVerificationCatalog,
});
camel_struct!(@ser pub struct ExportTrustBundleResultDto { file_name: String, bundle_sha256: String, entry_count: usize });
camel_struct!(@ser pub struct VerifyReceiptBundleResultDto {
    file_name: String, #[serde(flatten)] check: ReceiptCheck, #[serde(skip_serializing_if = "Option::is_none")] usage_summary: Option<String>,
    is_cryptographically_signed: bool, honesty_summary: String,
});
camel_struct!(@ser_eq pub struct ExpiryTestAlertResultDto { ok: bool, message: String });

fn selected_near_model(cfg: &CloakConfig) -> String {
    cfg.chat_models.get(&cloak_core::DoorRoute::Near).filter(|m| !m.trim().is_empty()).cloned().unwrap_or_else(|| DEFAULT_NEAR_MODEL.into())
}
fn expiry_from_view(view: serde_json::Value) -> ExpiryDto {
    let unreadable = || ExpiryDto::Unreadable { reason: "Cloak couldn't read the deposit details.".into() };
    let Some(wallet) = view.get("wallet").and_then(|v| v.as_object()) else { return unreadable(); };
    match wallet.get("note") {
        None | Some(serde_json::Value::Null) => ExpiryDto::NoDeposit,
        Some(note) => note.get("expiry_ts").and_then(|v| v.as_i64()).and_then(|ts| DateTime::from_timestamp(ts, 0))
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
        return ReleaseDto { version, binary_sha256: None, signature: CodeSignatureDto::unverified("Cloak couldn't find its own program file.".into()), update_key_id, commands: Vec::new() };
    };
    let hashed = exe.clone();
    let binary_sha256 = tokio::task::spawn_blocking(move || sha256_file_hex(&hashed)).await.ok().and_then(Result::ok);
    ReleaseDto { commands: verification_commands(&version, &exe), version, binary_sha256, signature: code_signature(&exe).await, update_key_id }
}
fn update_key_id(app: &AppHandle) -> Option<String> { minisign_key_id(app.config().plugins.0.get("updater")?.get("pubkey")?.as_str()?) }
fn base64_decode(text: &str) -> Option<Vec<u8>> { STANDARD_NO_PAD.decode(text.trim().trim_end_matches('=')).ok() }
fn minisign_key_id(pubkey: &str) -> Option<String> {
    let key = base64_decode(String::from_utf8(base64_decode(pubkey)?).ok()?.lines().nth(1)?)?;
    (key.len() == 42 && key.starts_with(b"Ed")).then(|| key[2..10].iter().rev().map(|b| format!("{b:02X}")).collect())
}
fn verification_commands(version: &str, exe: &Path) -> Vec<VerificationCommandDto> {
    #[cfg(target_os = "linux")] { linux_verification_commands(version, exe) }
    #[cfg(not(target_os = "linux"))] {
        let (app, inst) = (powershell_literal(&exe.to_string_lossy()), format!("\"$HOME\\Downloads\\Regents.Cloak_{version}_x64-setup.exe\""));
        let fp = |p: &str| format!("Get-FileHash -Algorithm SHA256 -LiteralPath {p}");
        let sig = |p: &str| format!("Get-AuthenticodeSignature -LiteralPath {p} | Format-List Status, SignerCertificate");
        [("App fingerprint", fp(&app)), ("App signature", sig(&app)), ("Installer fingerprint", fp(&inst)), ("Installer signature", sig(&inst))]
            .into_iter().map(|(label, command)| VerificationCommandDto { label, command }).collect()
    }
}
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn linux_verification_commands(version: &str, exe: &Path) -> Vec<VerificationCommandDto> {
    let app = format!("'{}'", exe.to_string_lossy().replace('\'', "'\\''"));
    [
        ("App fingerprint", format!("sha256sum {app}")),
        ("Package integrity", "if command -v dpkg >/dev/null 2>&1; then dpkg -V regents-cloak; elif command -v rpm >/dev/null 2>&1; then rpm -V regents-cloak; else echo 'Verify AppImage SHA-256 against GitHub Releases'; fi".into()),
        ("Installer fingerprint", format!("sha256sum ~/Downloads/*cloak*{version}*")),
    ].into_iter().map(|(label, command)| VerificationCommandDto { label, command }).collect()
}
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn powershell_literal(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('\'');
    for ch in text.chars() { if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') { quoted.push(ch); } quoted.push(ch); }
    quoted.push('\'');
    quoted
}

// Platform code-signature & test-alert checks
#[cfg(windows)]
const AUTHENTICODE_SCRIPT: &str = "$ErrorActionPreference='Stop';$s=Get-AuthenticodeSignature -LiteralPath $env:CLOAK_VERIFY_TARGET;$sub=$null;$tp=$null;if($null -ne $s.SignerCertificate){$sub=[string]$s.SignerCertificate.Subject;$tp=[string]$s.SignerCertificate.Thumbprint};[PSCustomObject]@{status=[string]$s.Status;message=[string]$s.StatusMessage;subject=$sub;thumbprint=$tp}|ConvertTo-Json -Compress";
#[cfg(windows)]
const TOAST_SCRIPT: &str = "$ErrorActionPreference='Stop';try{[Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]|Out-Null;[Windows.Data.Xml.Dom.XmlDocument,Windows.Data.Xml.Dom.XmlDocument,ContentType=WindowsRuntime]|Out-Null;$n=[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('sh.regents.cloak');$st=[string]$n.Setting;if($st -in @('DisabledForApplication','DisabledForUser','DisabledByGroupPolicy','DisabledByManifest')){$st}else{$x=New-Object Windows.Data.Xml.Dom.XmlDocument;$x.LoadXml('<toast><visual><binding template=''ToastGeneric''><text>Test alert</text><text>Windows can show alerts from Cloak.</text></binding></visual></toast>');$n.Show([Windows.UI.Notifications.ToastNotification]::new($x));'Accepted'}}catch{'Error: '+$_.Exception.Message}";

#[cfg(windows)]
async fn code_signature(exe: &Path) -> CodeSignatureDto {
    platform_io::run_powershell(AUTHENTICODE_SCRIPT, Some(("CLOAK_VERIFY_TARGET", exe.as_os_str()))).await.map_or_else(CodeSignatureDto::unverified, |a| authenticode_signature(&a))
}
#[cfg(target_os = "linux")]
async fn run_pkg(bin: &str, args: &[&str]) -> Result<std::process::Output, String> {
    let mut cmd = tokio::process::Command::new(bin); cmd.args(args);
    platform_io::run_bounded(cmd, std::time::Duration::from_secs(6)).await
}
#[cfg(target_os = "linux")]
async fn code_signature(exe: &Path) -> CodeSignatureDto {
    let exe_str = exe.to_string_lossy();
    for (bin, owner_arg, label) in [("dpkg", "-S", "Debian"), ("rpm", "-qf", "RPM")] {
        if let Ok(owner) = run_pkg(bin, &[owner_arg, &exe_str]).await && owner.status.success() {
            let raw = String::from_utf8_lossy(&owner.stdout);
            let pkg = if bin == "dpkg" { raw.split(':').next().unwrap_or("regents-cloak") } else { &raw }.trim().to_string();
            if let Ok(verify) = run_pkg(bin, &["-V", &pkg]).await {
                let ok = verify.status.success() && String::from_utf8_lossy(&verify.stdout).trim().is_empty();
                return CodeSignatureDto {
                    status: if ok { SignatureStatus::Unverified } else { SignatureStatus::Altered },
                    detail: if ok { format!("{bin} checked local {label} package files for {pkg} with no local changes, but Linux packages are not cryptographically signed. Verify the SHA-256 fingerprint above against GitHub Releases.") }
                        else { format!("{bin} reported modified files for {pkg}.") },
                    signer: None, thumbprint: None,
                };
            }
        }
    }
    CodeSignatureDto::unverified("Verify the SHA-256 fingerprint above against GitHub Releases (AppImage or standalone binary).".into())
}
#[cfg(not(any(windows, target_os = "linux")))]
async fn code_signature(_exe: &Path) -> CodeSignatureDto { CodeSignatureDto::unverified("Signature checks run on Windows and Linux.".into()) }

#[derive(Deserialize)] #[cfg_attr(not(windows), allow(dead_code))]
struct AuthenticodeAnswer { status: String, message: Option<String>, subject: Option<String>, thumbprint: Option<String> }

#[cfg_attr(not(windows), allow(dead_code))]
fn authenticode_signature(answer: &str) -> CodeSignatureDto {
    let Ok(a) = serde_json::from_str::<AuthenticodeAnswer>(answer) else { return CodeSignatureDto::unverified("Windows couldn't check the signature.".into()); };
    let filled = |t: Option<String>| t.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let (status, detail) = match a.status.as_str() {
        "Valid" => (SignatureStatus::Signed, "Windows checked the signature on this copy of Cloak.".into()),
        "NotSigned" => (SignatureStatus::Unsigned, "This copy of Cloak isn't signed.".into()),
        "HashMismatch" => (SignatureStatus::Altered, "This copy of Cloak changed after it was signed.".into()),
        "NotTrusted" => (SignatureStatus::Untrusted, "Windows doesn't trust the certificate that signed this copy.".into()),
        _ => (SignatureStatus::Unverified, filled(a.message).unwrap_or_else(|| "Windows couldn't check the signature.".into())),
    };
    CodeSignatureDto { status, detail, signer: filled(a.subject), thumbprint: filled(a.thumbprint) }
}
#[cfg_attr(not(windows), allow(dead_code))]
fn toast_outcome(answer: &str) -> ExpiryTestAlertResultDto {
    if answer == "Accepted" { return ExpiryTestAlertResultDto { ok: true, message: "Windows accepted the test alert.".into() }; }
    let message = platform_io::toast_refusal_reason(answer).map(str::to_string).unwrap_or_else(|| answer.strip_prefix("Error: ")
        .map_or_else(|| "Windows gave no clear answer about the test alert.".into(), |r| format!("Windows didn't show the test alert: {r}")));
    ExpiryTestAlertResultDto { ok: false, message }
}
#[cfg(windows)]
async fn test_alert() -> ExpiryTestAlertResultDto {
    platform_io::run_powershell(TOAST_SCRIPT, None).await.map_or_else(|message| ExpiryTestAlertResultDto { ok: false, message }, |a| toast_outcome(&a))
}
#[cfg(target_os = "linux")]
async fn test_alert() -> ExpiryTestAlertResultDto {
    match crate::expiry_care::send_linux_notice("Test alert", "Linux desktop notifications are working for Cloak.").await {
        Ok(()) => ExpiryTestAlertResultDto { ok: true, message: "Linux desktop accepted the test alert.".into() },
        Err(message) => ExpiryTestAlertResultDto { ok: false, message },
    }
}
#[cfg(not(any(windows, target_os = "linux")))]
async fn test_alert() -> ExpiryTestAlertResultDto { ExpiryTestAlertResultDto { ok: false, message: "Test alerts run on Windows and Linux.".into() } }

async fn save_bundle(
    app: AppHandle, title: &'static str, file_name: String, entries: Vec<ReceiptEntry>, build: BuildPosture, att: Option<AttestationSummary>, exported_at: DateTime<Utc>,
) -> Result<Option<(String, SavedReceipts)>, AppError> {
    let saved = receipt_bundle(entries, build, att, exported_at).map_err(|_| AppError::Storage("Cloak couldn't write the receipt.".into()))?;
    Ok(platform_io::save_owner_only_dialog(app, title, file_name, "Receipt", "json", saved.bytes.clone(), "Cloak couldn't save the receipt file.").await?
        .map(|name| (name, saved)))
}

#[tauri::command]
pub async fn get_trust_proofs_snapshot(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<TrustProofsSnapshotDto, AppError> {
    let cfg = runtime.door_state.config();
    let (profile, model) = (cfg.security_profile(), selected_near_model(&cfg));
    let (check, check_stop, mut receipts) = runtime.trust_state.view(&model);
    receipts.sort_by_key(|a| std::cmp::Reverse(a.sent_at));
    let hardware = HardwareDto {
        allows_near: profile.allows_near(), offline_session_enforced: cfg.offline_session_enforced, model, near_tor: cfg.firewall_snapshot.near_tor,
        tor_running: runtime.tor_manager.socks_addr().is_some(), helper_installed: locate_near_sidecar().is_some(),
        require_signature: cfg.firewall_snapshot.near_require_signature, freshness: cfg.proof_freshness,
        check: check.as_ref().and_then(PassedCheck::details), check_stop, sessions: runtime.trust_state.sessions(),
    };
    let release = runtime.trust_state.release_facts_cached(&app).await;
    let expiry = deposit_expiry(&runtime, profile.allows_zkapi()).await;
    let observed = match &expiry {
        ExpiryDto::Deposit { expires_at } => { let ts = u64::try_from(expires_at.timestamp()).ok(); if ts.is_some() { crate::expiry_care::sync_observed_expiry(&runtime, ts); } ts }
        ExpiryDto::NoDeposit => { crate::expiry_care::sync_observed_expiry(&runtime, None); None }
        _ => None,
    };
    Ok(TrustProofsSnapshotDto {
        profile, hardware, release, expiry, expiry_care: crate::expiry_care::care_snapshot(&runtime, observed), receipts,
        formal_catalog: formal_verification_catalog(),
    })
}
#[tauri::command]
pub async fn export_trust_receipt_bundle(app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>) -> Result<Option<ExportTrustBundleResultDto>, AppError> {
    let cfg = runtime.door_state.config();
    let model = selected_near_model(&cfg);
    let (check, _, receipts) = runtime.trust_state.view(&model);
    let release = runtime.trust_state.release_facts_cached(&app).await;
    let build = windows_build_posture(release.version.clone(), cfg.security_profile().title(), release.binary_sha256.clone());
    let exported_at = Utc::now();
    let file_name = format!("cloak-trust-receipts-{}.json", exported_at.format("%Y-%m-%dT%H-%M-%SZ"));
    Ok(save_bundle(app, "Export Receipts", file_name, receipts, build, check.and_then(|c| c.attestation(&model)), exported_at).await?
        .map(|(file_name, s)| ExportTrustBundleResultDto { file_name, bundle_sha256: s.digest, entry_count: s.entry_count }))
}
#[tauri::command]
pub async fn export_chat_receipt(
    app: AppHandle, runtime: State<'_, Arc<CloakRuntime>>, request: SentRequestDto, signature: Option<NearSignatureDto>, restored_count: Option<u32>,
) -> Result<Option<String>, AppError> {
    let entry = chat_receipt(&runtime.trust_state, &request, signature.as_ref(), restored_count)?;
    let file_name = format!("cloak-receipt-{}.json", &entry.receipt_id.as_uuid().to_string()[..8]);
    let build = windows_build_posture(app.package_info().version.to_string(), runtime.door_state.config().security_profile().title(), None);
    Ok(save_bundle(app, "Export Receipt", file_name, vec![entry], build, None, Utc::now()).await?.map(|(_, s)| s.digest[..10].to_string()))
}
#[tauri::command]
pub async fn verify_trust_receipt_file(app: AppHandle) -> Result<Option<VerifyReceiptBundleResultDto>, AppError> {
    let Some(path) = platform_io::pick_file_dialog(app, "Verify Receipt", "Receipt", "json").await? else { return Ok(None); };
    tokio::task::spawn_blocking(move || {
        let (check, usage_summary, is_cryptographically_signed, honesty_summary) = check_receipt_file_with_usage(&path);
        Ok(Some(VerifyReceiptBundleResultDto { file_name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), check, usage_summary, is_cryptographically_signed, honesty_summary }))
    }).await.map_err(|_| AppError::Storage("Checking stopped before it finished.".into()))?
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

    const FIXTURE_CANONICAL: &str = concat!(
        r#"{"build":{"binarySHA256":"6c83abc132644423c307d9a2da938e8e21603067083ee83351ce4f78268cc8ed","release":"0.6.4","securityProfile":"Private Cloud"},"entries":[{"destination":"cloud-api.near.ai (Intel TDX + GPU TEE)","modelName":"Qwen/Qwen3.8-27B","#,
        r#""nearSignature":{"chatId":"chatcmpl-123","kind":"provider_tee","requestHash":"reqhash","responseHash":"resphash","signingAddress":"0xAbC","signingAlgo":"ecdsa","verified":true},"outgoingTextSHA256":"448775f3c2fe7a47976d2aa422de1fee9db0fd3fe2c7507c3e7f010d858ff4e4","priorTurnCount":1,"providerName":"NEAR TEE","#,
        r#""receiptID":"11111111-2222-3333-4444-55555555AAAA","replacedKinds":["EMAIL","PERSON"],"replacementCount":2,"restoredPlaceholderCount":2,"rewrittenLocally":false,"sentAt":"2026-12-05T20:00:00Z","spendingDetail":"Billed to your NEAR AI account.","spendingMethod":"NEAR API key","transport":"Tor"}],"#,
        r#""exportedAt":"2026-12-05T20:01:00Z","schemaVersion":1,"teeAttestation":{"checkedAt":"2026-12-05T19:59:00Z","isHybridPostQuantumTLS":true,"modelID":"Qwen/Qwen3.8-27B","tlsKeyExchange":"X25519MLKEM768","tlsProtocol":"TLSv1.3"}}"#,
    );
    const FIXTURE_DIGEST: &str = "8bd3c3aa843e53c8a692a3e0174e1849060517d20a2166dc340e03a6f8799c29";
    const MAC_FILE: &str = concat!(
        "{\n  \"build\" : {\n    \"appleCDHash\" : \"e8d1d885569167f2fcd6e93217f4d66f3e9cf35d\",\n    \"appleTeamID\" : \"367G3Z7G3J\",\n    \"binarySHA256\" : \"6c83abc132644423c307d9a2da938e8e21603067083ee83351ce4f78268cc8ed\",\n    \"pqKeyFingerprint\" : \"f00d\",\n    \"release\" : \"0.6.11\",\n    \"securityProfile\" : \"All modes\"\n  },\n",
        "  \"bundleSHA256\" : \"4ae8493b16e0d5e159e180c061d5dcfb6d61879df0e998e4f0a4c201791da108\",\n  \"entries\" : [\n    {\n      \"degradedNotice\" : \"Neural PII detector unavailable; pattern masking only.\",\n      \"destination\" : \"NEAR AI · deepseek-ai/DeepSeek-V3.1\",\n      \"modelName\" : \"deepseek-ai/DeepSeek-V3.1\",\n",
        "      \"nearSignature\" : {\n        \"chatId\" : \"chatcmpl-9\",\n        \"kind\" : \"gateway\",\n        \"requestHash\" : \"aa\",\n        \"responseHash\" : \"bb\",\n        \"signingAddress\" : \"0x1234abcd\",\n        \"signingAlgo\" : \"ecdsa\",\n        \"verified\" : true\n      },\n",
        "      \"outgoingTextSHA256\" : \"b68919aff001d8366249403a2544fba2d833084f1ad22839b6310aadacb6a138\",\n      \"priorTurnCount\" : 4,\n      \"providerName\" : \"NEAR AI\",\n      \"receiptID\" : \"C0FFEE00-1234-4ABC-8DEF-001122334455\",\n      \"replacedKinds\" : [\n        \"EMAIL\",\n        \"PERSON\"\n      ],\n",
        "      \"replacementCount\" : 3,\n      \"restoredPlaceholderCount\" : 1,\n      \"rewrittenLocally\" : true,\n      \"sentAt\" : \"2026-12-05T23:40:12Z\",\n      \"spendingDetail\" : \"Billed to your configured NEAR AI account.\",\n      \"spendingMethod\" : \"NEAR API key\",\n",
        r##"      "transport" : "Tor · hardware-attested NEAR enclave · \"E2EE\" \\ v4/x\nline\ttab \u0001 \b\f\r\u000b\u001b\u001f{DEL}{LS} é 🔒""##,
        "\n    },\n    {\n      \"destination\" : \"Venice AI · venice-uncensored\",\n      \"modelName\" : \"venice-uncensored\",\n      \"outgoingTextSHA256\" : \"2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824\",\n      \"priorTurnCount\" : 0,\n      \"providerName\" : \"Venice AI\",\n",
        "      \"receiptID\" : \"0BADF00D-0000-4000-8000-00000000BEEF\",\n      \"replacedKinds\" : [\n\n      ],\n      \"replacementCount\" : 0,\n      \"restoredPlaceholderCount\" : 0,\n      \"rewrittenLocally\" : false,\n      \"sentAt\" : \"2026-12-05T23:01:00Z\",\n      \"spendingDetail\" : \"Billed to your configured Venice key.\",\n",
        "      \"spendingMethod\" : \"Venice API key\",\n      \"transport\" : \"Direct HTTPS · Venice AI\"\n    }\n  ],\n  \"exportedAt\" : \"2026-12-05T23:48:14Z\",\n  \"redactionPolicy\" : \"Redacted audit metadata only: raw PII originals, secrets, and plaintext prompts are omitted.\",\n  \"schemaVersion\" : 1,\n",
        "  \"teeAttestation\" : {\n    \"checkedAt\" : \"2026-12-05T23:39:00Z\",\n    \"isHybridPostQuantumTLS\" : true,\n    \"modelID\" : \"deepseek-ai/DeepSeek-V3.1\",\n    \"tlsKeyExchange\" : \"X25519MLKEM768\",\n    \"tlsProtocol\" : \"TLSv1.3\"\n  }\n}",
    );

    fn sent(turn_id: &str, sent_at: &str, masked_count: u32) -> SentRequestDto {
        SentRequestDto {
            turn_id: turn_id.into(), sent_at: sent_at.into(), route: DoorRoute::Near, model: "Qwen/Qwen3.8-27B".into(),
            destination: "cloud-api.near.ai (Intel TDX + GPU TEE)".into(), via_tor: true, message: "Email [EMAIL 1] about [PERSON 1]".into(),
            rewritten_locally: false, masked_count, masked_kinds: vec!["PERSON".into(), "EMAIL".into(), "EMAIL".into()],
            secrets_scrubbed: 0, secret_kinds: Vec::new(), earlier_messages: 2, note_files: Vec::new(),
            spending_method: "NEAR API key".into(), spending_detail: "Billed to your NEAR AI account.".into(),
        }
    }
    fn model_sig() -> NearSignatureDto {
        NearSignatureDto::ModelVerified(NearSignedDto { completion: "chatcmpl-123".into(), algorithm: "ecdsa".into(), signer_key: "0xAbC".into(), request_hash: "reqhash".into(), response_hash: "resphash".into() })
    }
    fn proof(passed_at: u64) -> NearAttestationProof {
        NearAttestationProof {
            passed_at, model_servers: 2, gpus: 8, model_key: "key".into(), gateway_tls_key_sha256: "tls".into(),
            tls_protocol: Some("TLSv1.3".into()), tls_cipher_suite: Some("TLS_AES_256_GCM_SHA384".into()), tls_key_exchange: Some("X25519MLKEM768".into()), hybrid_pqc: true,
        }
    }
    fn check_bytes(b: &[u8]) -> ReceiptCheck { map_bundle_check(verify_receipt_bundle_bytes(b)).0 }
    fn at(text: &str) -> DateTime<Utc> { ReceiptTime::parse(text).unwrap().as_datetime() }
    fn mac_file() -> String { MAC_FILE.replace("{DEL}", "\u{7f}").replace("{LS}", "\u{2028}") }

    #[test]
    fn receipt_digest_redaction_ordering_and_tamper_refusal() {
        assert_eq!(sha256_hex(b"Email [EMAIL 1] about [PERSON 1]"), "448775f3c2fe7a47976d2aa422de1fee9db0fd3fe2c7507c3e7f010d858ff4e4");
        assert_eq!(sha256_hex(FIXTURE_CANONICAL.as_bytes()), FIXTURE_DIGEST);
        let entry = receipt_entry_from_sent(&sent("11111111-2222-3333-4444-55555555aaaa", "2026-12-05T20:00:00Z", 2), Some(&model_sig()), 2).unwrap();
        let build = windows_build_posture("0.6.4".into(), "Private Cloud", Some("6c83abc132644423c307d9a2da938e8e21603067083ee83351ce4f78268cc8ed".into()));
        let saved = receipt_bundle(vec![entry], build, PassedCheck { proof: proof(1_796_500_740), via_tor: true }.attestation("Qwen/Qwen3.8-27B"), at("2026-12-05T20:01:00Z") + chrono::Duration::milliseconds(750)).unwrap();
        assert_eq!((saved.digest.as_str(), saved.entry_count), (FIXTURE_DIGEST, 1));
        let bundle: ReceiptBundle = serde_json::from_slice(&saved.bytes).unwrap();
        assert_eq!((bundle.bundle_sha256.as_str(), bundle.redaction_policy.as_str(), bundle.recompute_digest().unwrap().as_str()), (FIXTURE_DIGEST, cloak_core::REDACTION_POLICY, FIXTURE_DIGEST));
        assert_eq!(check_bytes(&saved.bytes), ReceiptCheck::Intact { entry_count: 1, release: "0.6.4".into(), bundle_sha256: FIXTURE_DIGEST.into() });
        let text = String::from_utf8(saved.bytes).unwrap();
        assert!(!text.contains("Email [EMAIL 1]") && !text.contains("[PERSON 1]"));
        for (from, to) in [
            ("\"replacementCount\" : 2", "\"replacementCount\" : 1"), ("\"transport\" : \"Tor\"", "\"transport\" : \"Direct HTTPS\""),
            ("\"exportedAt\" : \"2026-12-05T20:01:00Z\"", "\"exportedAt\" : \"2026-12-05T20:01:01Z\""),
            ("\"isHybridPostQuantumTLS\" : true", "\"isHybridPostQuantumTLS\" : false"),
            (FIXTURE_DIGEST, "0bd3c3aa843e53c8a692a3e0174e1849060517d20a2166dc340e03a6f8799c29"),
        ] { assert!(text.contains(from) && check_bytes(text.replace(from, to).as_bytes()) == ReceiptCheck::Altered, "{from}"); }

        let older = receipt_entry_from_sent(&sent("11111111-2222-3333-4444-555555555555", "2026-12-05T19:00:00Z", 0), None, 0).unwrap();
        let newer = receipt_entry_from_sent(&sent("22222222-2222-3333-4444-555555555555", "2026-12-05T20:00:00Z", 0), None, 0).unwrap();
        let ordered = receipt_bundle(vec![older.clone(), newer.clone()], windows_build_posture("0.6.4".into(), "Private Cloud", None), None, Utc::now()).unwrap();
        assert_eq!(serde_json::from_slice::<ReceiptBundle>(&ordered.bytes).unwrap().entries, vec![newer, older]);
        assert_eq!((read_capped(&[7u8; 10][..], 10).unwrap(), read_capped(&[7u8; 11][..], 10).unwrap()), (Some(vec![7u8; 10]), None));
        let dir = tempfile::TempDir::new().unwrap();
        let file_path = dir.path().join("bundle.json");
        std::fs::write(&file_path, &ordered.bytes).unwrap();
        assert!(matches!(check_receipt_file_with_usage(&file_path).0, ReceiptCheck::Intact { entry_count: 2, .. }));
    }

    #[test]
    fn mac_receipt_compatibility_usage_and_hostile_inputs() {
        let file = mac_file();
        assert_eq!(check_bytes(file.as_bytes()), ReceiptCheck::Intact { entry_count: 2, release: "0.6.11".into(), bundle_sha256: "4ae8493b16e0d5e159e180c061d5dcfb6d61879df0e998e4f0a4c201791da108".into() });
        let mut bundle: ReceiptBundle = serde_json::from_str(&file).unwrap();
        assert_eq!(mac_pretty_json(&bundle).unwrap(), file.as_bytes());
        bundle.build.release = "0.6.13".into();
        bundle.entries[0].usage = Some(TrustUsageSummary {
            compute_value_micro_usd: Some(12_500), cost_source: "reported".into(), diem_credits_micro_usd: Some(12_500),
            eth_spent_gwei: None, funding_kind: "account_credit".into(), note: "Reported by Venice API key.".into(),
            rail_label: Some("Venice account — DIEM / credits".into()), status: "settled".into(), usd_credits_micro_usd: Some(250),
        });
        bundle.bundle_sha256 = bundle.recompute_digest().unwrap();
        let pretty = mac_pretty_json(&bundle).unwrap();
        assert_eq!(check_bytes(&pretty), ReceiptCheck::Intact { entry_count: 2, release: "0.6.13".into(), bundle_sha256: bundle.bundle_sha256.clone() });
        let decoded: ReceiptBundle = serde_json::from_slice(&pretty).unwrap();
        assert_eq!(mac_pretty_json(&decoded).unwrap(), pretty);
        assert_eq!(check_bytes(String::from_utf8(pretty).unwrap().replace("\"diemCreditsMicroUSD\" : 12500", "\"diemCreditsMicroUSD\" : 12501").as_bytes()), ReceiptCheck::Altered);
        let summary = format_usage_totals(&decoded.usage_totals()).expect("usage summary");
        assert!(summary.contains("DIEM") && summary.contains("credits") && summary.contains("compute"), "{summary}");

        let reported = VeniceCost { diem: Some(0.014), usd: Some(0.0005) };
        let key_u = build_turn_usage(DoorRoute::Venice, VenicePays::Key, Some(&reported), false);
        assert_eq!((key_u.funding_kind.as_str(), key_u.cost_source.as_str(), key_u.status.as_str(), key_u.diem_credits_micro_usd, key_u.usd_credits_micro_usd, key_u.compute_value_micro_usd),
            ("account_credit", "reported", "settled", Some(14_000), Some(500), Some(14_500)));
        let miss_u = build_turn_usage(DoorRoute::Venice, VenicePays::Key, None, false);
        let fail_u = build_turn_usage(DoorRoute::Venice, VenicePays::Wallet, Some(&reported), true);
        assert_eq!((miss_u.status.as_str(), miss_u.cost_source.as_str(), miss_u.compute_value_micro_usd), ("unresolved", "unknown", None));
        assert_eq!((fail_u.funding_kind.as_str(), fail_u.status.as_str(), fail_u.compute_value_micro_usd), ("wallet_payment", "unresolved", None));
        let entry = receipt_entry_from_sent_with_usage(&sent("11111111-2222-3333-4444-55555555aaaa", "2026-12-06T12:00:00Z", 1), None, 1, Some(key_u)).unwrap();
        let saved = receipt_bundle(vec![entry], windows_build_posture("0.7.1".into(), "Cloud allowed", None), None, at("2026-12-06T12:01:00Z")).unwrap();
        assert!(matches!(check_bytes(&saved.bytes), ReceiptCheck::Intact { entry_count: 1, .. }));

        let deep = "[".repeat(10_000) + &"]".repeat(10_000);
        for raw in [&b""[..], b"null", b"[]", b"\"receipt\"", &[0xff, 0xfe, 0x7b]] { assert_eq!(check_bytes(raw), ReceiptCheck::Unreadable); }
        assert_eq!(check_bytes(file.replacen("\"build\" : {", &format!("\"build\" : {deep}, \"was\" : {{"), 1).as_bytes()), ReceiptCheck::Unreadable);
        for (from, to) in [
            ("\"priorTurnCount\" : 4", "\"priorTurnCount\" : 99999999999999999999"), ("\"priorTurnCount\" : 4", "\"priorTurnCount\" : 4.5"),
            ("\"schemaVersion\" : 1", "\"schemaVersion\" : \"1\""), ("\"verified\" : true", "\"verified\" : \"yes\""),
            ("\"sentAt\" : \"2026-12-05T23:01:00Z\"", "\"sentAt\" : \"2026-12-05T23:01:00.5Z\""), ("\"sentAt\" : \"2026-12-05T23:01:00Z\"", "\"sentAt\" : \"2026-13-05T23:01:00Z\""),
            ("\"receiptID\" : \"0BADF00D-0000-4000-8000-00000000BEEF\"", "\"receiptID\" : \"0BADF00D000040008000-00000000BEEF\""),
            ("\"release\" : \"0.6.11\",", "\"release\" : \"0.6.11\", \"release\" : \"9\","), ("\"bundleSHA256\" : \"4ae8", "\"bundleSHA256\" : null, \"x\" : \""),
        ] { assert_eq!(check_bytes(file.replace(from, to).as_bytes()), ReceiptCheck::Unreadable, "{from}"); }
        assert_eq!(check_bytes(file.replace("\"schemaVersion\" : 1", "\"schemaVersion\" : 3").as_bytes()), ReceiptCheck::Unsupported);
        assert!(matches!(check_bytes(file.replacen("{\n", &format!("{{\n  \"extra\" : {deep},\n"), 1).as_bytes()), ReceiptCheck::Intact { .. }));

        let mut value: serde_json::Value = serde_json::from_str(&file.replace("C0FFEE00-1234-4ABC-8DEF-001122334455", "c0ffee00-1234-4abc-8def-001122334455")).unwrap();
        let mut payload = value.as_object().unwrap().clone();
        payload.remove("redactionPolicy"); payload.remove("bundleSHA256");
        value["bundleSHA256"] = serde_json::Value::String(sha256_hex(&serde_json::to_vec(&payload).unwrap()));
        assert_eq!(check_bytes(&serde_json::to_vec(&value).unwrap()), ReceiptCheck::Altered);
    }

    #[test]
    fn trust_state_signatures_stops_expiry_authenticode_keys_and_quoting() {
        let state = TrustState::default();
        state.check_passed("a", &proof(1_796_500_740), true); state.check_passed("b", &proof(1_796_500_000), false);
        assert_eq!(state.view("a").0.map(|c| c.via_tor), Some(true));
        state.check_stopped("a", "attestation_failed");
        assert!(state.view("a").0.is_none() && state.view("a").1 == Some(stop_reason("attestation_failed")) && state.view("b").0.is_some() && state.view("b").1.is_none());
        state.check_passed("a", &proof(1_796_500_800), true); assert_eq!(state.view("a").1, None);
        state.check_stopped("a", "near_unreachable"); state.clear_checks();
        assert_eq!((state.view("a").0, state.view("a").1, state.view("b").0), (None, None, None));

        state.check_passed("a", &proof(1_796_500_740), true);
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { let _held = state.session(); panic!("boom"); })).is_err());
        assert!(state.session.is_poisoned() && state.view("a").0.is_some());
        state.check_passed("b", &proof(1_796_500_740), false); assert!(state.view("b").0.is_some());

        let masked = sent("11111111-2222-3333-4444-55555555aaaa", "2026-12-05T20:00:00Z", 2);
        let dedup = TrustState::default();
        dedup.record_receipt(receipt_entry_from_sent(&masked, None, 0).unwrap());
        dedup.record_receipt(receipt_entry_from_sent(&masked, None, 2).unwrap());
        assert_eq!((dedup.view("a").2.len(), dedup.view("a").2[0].restored_placeholder_count), (1, 2));

        let fresh = TrustState::default();
        assert!(matches!(chat_receipt(&fresh, &masked, None, None), Err(AppError::NotFound(_))));
        let rebuilt = chat_receipt(&fresh, &masked, Some(&model_sig()), Some(2)).unwrap();
        assert!(rebuilt.restored_placeholder_count == 2 && rebuilt.near_signature.is_some());
        fresh.record_receipt(receipt_entry_from_sent(&masked, Some(&model_sig()), 2).unwrap());
        let kept = chat_receipt(&fresh, &masked, None, None).unwrap();
        assert!(kept.restored_placeholder_count == 2 && kept.near_signature.is_some());
        fresh.remove_receipts_by_str(std::slice::from_ref(&masked.turn_id));
        assert!(matches!(chat_receipt(&fresh, &masked, None, None), Err(AppError::NotFound(_))));
        assert_eq!(chat_receipt(&fresh, &sent("22222222-2222-3333-4444-55555555aaaa", "2026-12-05T20:00:00Z", 0), None, None).unwrap().restored_placeholder_count, 0);
        assert!(matches!(chat_receipt(&fresh, &sent("not-a-turn", "2026-12-05T20:00:00Z", 0), None, None), Err(AppError::InvalidInput(_))));

        let NearSignatureDto::ModelVerified(signed) = model_sig() else { unreachable!() };
        for (sig, kind, ok, chat) in [
            (model_sig(), "provider_tee", true, Some("chatcmpl-123")), (NearSignatureDto::GatewayVerified(signed), "gateway", true, Some("chatcmpl-123")),
            (NearSignatureDto::Unavailable { completion: Some("chatcmpl-1".into()) }, "unverified", false, Some("chatcmpl-1")),
            (NearSignatureDto::InvalidBlocked, "unverified", false, None), (NearSignatureDto::UnavailableBlocked, "unverified", false, None),
        ] { let s = signature_summary(&sig); assert_eq!((s.kind.as_str(), s.verified, s.chat_id.as_deref()), (kind, ok, chat)); }
        for c in ["attestation_failed", "near_unreachable", "near_sidecar_missing", "near_sidecar_io", "invalid_upstream_response"] { assert!(stop_drops_check(c)); }
        for c in ["near_failed", "near_unauthorized", "insufficient_funds", "rate_limited", "invalid_request_error"] { assert!(!stop_drops_check(c)); }

        use serde_json::json;
        assert_eq!(expiry_from_view(json!({"wallet": {"has_note": false, "pending_request": false}})), ExpiryDto::NoDeposit);
        assert_eq!(expiry_from_view(json!({"wallet": {"has_note": true, "note": {"note_id": 1, "expiry_ts": 1_795_000_000}}})), ExpiryDto::Deposit { expires_at: DateTime::from_timestamp(1_795_000_000, 0).unwrap() });
        for u in [json!({}), json!({"wallet": "x"}), json!({"wallet": {"note": {"expiry_ts": "soon"}}}), json!({"wallet": {"note": {"expiry_ts": i64::MAX}}})] { assert!(matches!(expiry_from_view(u), ExpiryDto::Unreadable { .. })); }
        let read_ac = |st: &str| authenticode_signature(&format!(r#"{{"status":"{st}","message":"","subject":" CN=Regents ","thumbprint":"AB12"}}"#));
        for (raw, exp) in [("Valid", SignatureStatus::Signed), ("NotSigned", SignatureStatus::Unsigned), ("HashMismatch", SignatureStatus::Altered), ("NotTrusted", SignatureStatus::Untrusted), ("UnknownError", SignatureStatus::Unverified)] { assert_eq!(read_ac(raw).status, exp); }
        assert!(read_ac("Valid").signer.as_deref() == Some("CN=Regents") && authenticode_signature("not json").status == SignatureStatus::Unverified);
        let nulls = authenticode_signature(r#"{"status":"NotSigned","message":null,"subject":null,"thumbprint":null}"#);
        assert_eq!((nulls.signer, nulls.thumbprint), (None, None));

        let pubkey = serde_json::from_str::<serde_json::Value>(include_str!("../tauri.conf.json")).unwrap()["plugins"]["updater"]["pubkey"].as_str().unwrap().to_string();
        let commented = String::from_utf8(base64_decode(&pubkey).unwrap()).unwrap().lines().next().unwrap().rsplit(' ').next().unwrap().to_string();
        assert_eq!((minisign_key_id(&pubkey).as_deref(), minisign_key_id("bm90IGEga2V5"), base64_decode("aGk="), base64_decode("a$")), (Some(commented.as_str()), None, Some(b"hi".to_vec()), None));
        assert_eq!(powershell_literal("C:\\Users\\O'Brien\u{2019}s $HOME\\Cloak.exe"), "'C:\\Users\\O''Brien\u{2019}\u{2019}s $HOME\\Cloak.exe'");
        let cmds = linux_verification_commands("0.9.4", Path::new("/opt/O'Brien/regents-cloak"));
        assert!(cmds.len() == 3 && cmds[0].command == "sha256sum '/opt/O'\\''Brien/regents-cloak'" && cmds[1].command.contains("dpkg -V") && cmds[1].command.contains("rpm -V") && !cmds[1].command.contains("|| echo") && cmds[2].command.contains("0.9.4"));
        assert!(toast_outcome("Accepted").ok);
        for r in ["DisabledForApplication", "DisabledForUser", "DisabledByGroupPolicy", "DisabledByManifest", "Error: Element not found.", ""] { assert!(!toast_outcome(r).ok); }
        assert_eq!(PassedCheck { proof: proof(1_796_500_740), via_tor: true }.details().map(|d| d.checked_at), Some(at("2026-12-05T19:59:00Z")));
        let far = PassedCheck { proof: proof(u64::MAX), via_tor: true };
        assert!(far.details().is_none() && far.attestation("m").is_none());
    }
}
