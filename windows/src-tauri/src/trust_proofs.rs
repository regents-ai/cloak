//! Verifiable Privacy & Trust/Proofs backend for Regents Cloak on Windows:
//! 1. Live Hardware TEE & Hybrid Post-Quantum TLS Attestation (NEAR AI Intel TDX + NVIDIA GPU)
//! 2. Build & Release Verification (executable SHA-256, Windows Authenticode check, embedded
//!    Tauri updater public key fingerprint, on-disk sidecar SHA-256 hashes, PowerShell commands)
//! 3. Repo-Checked Formal Specs (6 Everystate TLA+ models / 20 configs + 6 OpenShell Z3 checks)
//!    clearly separated from live safeguards on this PC
//! 4. zkAPI 30-Day Expiry Inspection & Honest Windows Toast Alert Test
//! 5. Canonical Cross-Platform (`CloudReceiptBundle` schemaVersion 1) Redacted Audit Receipt
//!    Exporter & On-Disk SHA-256 Integrity Verifier

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Duration as ChronoDuration, SecondsFormat, Utc};
use cloak_core::{TorState, VmState, storage};
use cloak_door::{
    NearAttestationProof, locate_llama_server, locate_near_sidecar, locate_sender_sidecar,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::contract::{NearSignatureDto, NearSignedDto, SentRequestDto};
use crate::{AppError, CloakRuntime, DEFAULT_NEAR_MODEL};

const MAX_SESSION_RECEIPTS: usize = 200;
const TAURI_CONF_JSON: &str = include_str!("../tauri.conf.json");

pub const GITHUB_RELEASES_URL: &str = "https://github.com/regents-ai/cloak/releases";
pub const WEBSITE_INSTALL_URL: &str = "https://regents.sh/cloak";

/// In-memory Trust & Proofs session state held inside `CloakRuntime`.
#[derive(Debug, Default)]
pub struct TrustSessionState {
    pub last_near_attestation: Option<NearAttestationRecordDto>,
    pub session_receipts: Vec<SessionCloudReceiptDto>,
}

impl TrustSessionState {
    pub fn record_near_proof(
        &mut self,
        model: &str,
        proof: &NearAttestationProof,
        via_tor: bool,
    ) {
        let key_fp: String = proof.model_key.chars().take(16).collect();
        let tls_fp: String = proof.gateway_tls_key_sha256.chars().take(16).collect();
        self.last_near_attestation = Some(NearAttestationRecordDto {
            model: model.to_string(),
            checked_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
            model_servers: proof.model_servers,
            gpus: proof.gpus,
            model_key_fingerprint: format!("{key_fp}…"),
            gateway_tls_sha256: format!("{tls_fp}…"),
            tls_protocol: proof.tls_protocol.clone(),
            tls_key_exchange: proof.tls_key_exchange.clone(),
            hybrid_pqc: proof.hybrid_pqc,
            route_label: if via_tor { "Tor" } else { "Direct" }.to_string(),
            summary: proof.summary(),
        });
    }

    pub fn record_sent_receipt(
        &mut self,
        request: SentRequestDto,
        near_signature: Option<NearSignatureDto>,
        restored_count: u32,
    ) {
        self.session_receipts
            .retain(|existing| existing.request.turn_id != request.turn_id);
        self.session_receipts.insert(
            0,
            SessionCloudReceiptDto {
                request,
                near_signature,
                restored_count,
            },
        );
        if self.session_receipts.len() > MAX_SESSION_RECEIPTS {
            self.session_receipts.truncate(MAX_SESSION_RECEIPTS);
        }
    }

    pub fn clear_sensitive_state(&mut self) {
        self.last_near_attestation = None;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NearAttestationRecordDto {
    pub model: String,
    pub checked_at: String,
    pub model_servers: usize,
    pub gpus: usize,
    pub model_key_fingerprint: String,
    pub gateway_tls_sha256: String,
    pub tls_protocol: Option<String>,
    pub tls_key_exchange: Option<String>,
    pub hybrid_pqc: bool,
    pub route_label: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareTrustDto {
    pub allows_near: bool,
    pub profile_title: String,
    pub selected_model: String,
    pub near_tor: bool,
    pub tor_running: bool,
    pub near_require_signature: bool,
    pub near_sidecar_available: bool,
    pub proof_age_secs: u64,
    pub last_proof: Option<NearAttestationRecordDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeSignaturePostureDto {
    /// One of `"signed_valid"`, `"unsigned"`, `"invalid"`, `"dev_unverified"`.
    pub status: String,
    pub pill_label: String,
    pub signer: Option<String>,
    pub thumbprint: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BundledBinaryCheckDto {
    pub name: String,
    pub present: bool,
    pub path: Option<String>,
    pub sha256: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationCommandDto {
    pub label: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseTrustDto {
    pub version: String,
    pub platform: String,
    pub executable_path: String,
    pub binary_sha256: Option<String>,
    pub code_signature: CodeSignaturePostureDto,
    pub updater_key_fingerprint: Option<String>,
    pub pq_key_fingerprint: Option<String>,
    pub bundled_binaries: Vec<BundledBinaryCheckDto>,
    pub verification_commands: Vec<VerificationCommandDto>,
    pub github_releases_url: String,
    pub website_install_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormalSpecDto {
    pub id: String,
    pub name: String,
    pub engine: String,
    pub mapped_code: String,
    pub invariants: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveSafeguardsDto {
    pub firewall_level: String,
    pub block_secrets: bool,
    pub mask_entities: bool,
    pub neural_pii: bool,
    pub vm_state: String,
    pub vm_summary: String,
    pub tor_state: String,
    pub tor_bootstrap_percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormalTrustDto {
    pub tla_model_count: usize,
    pub tla_config_count: usize,
    pub conformance_check_count: usize,
    pub z3_evaluated_count: usize,
    pub z3_unsupported_count: usize,
    pub z3_summary_note: String,
    pub scope_disclaimer: String,
    pub state_machines: Vec<FormalSpecDto>,
    pub containment_policies: Vec<FormalSpecDto>,
    pub live_safeguards: LiveSafeguardsDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpiryReminderDto {
    pub id: String,
    pub label: String,
    pub fire_at: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpiryTrustDto {
    pub allows_zkapi: bool,
    pub vm_running: bool,
    pub deposit_expires_at: Option<String>,
    pub reminders: Vec<ExpiryReminderDto>,
    pub background_alerts_supported: bool,
    pub auto_withdraw_supported: bool,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCloudReceiptDto {
    pub request: SentRequestDto,
    pub near_signature: Option<NearSignatureDto>,
    pub restored_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustProofsSnapshotDto {
    pub profile_title: String,
    pub security_profile: String,
    pub hardware: HardwareTrustDto,
    pub release: ReleaseTrustDto,
    pub formal: FormalTrustDto,
    pub expiry: ExpiryTrustDto,
    pub receipts: Vec<SessionCloudReceiptDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportTrustBundleResultDto {
    pub file_name: String,
    pub bundle_sha256: String,
    pub entry_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyReceiptBundleResultDto {
    pub file_name: String,
    pub valid: bool,
    pub digest_matches: bool,
    pub unsupported_schema_version: bool,
    pub schema_version: Option<u64>,
    pub release: Option<String>,
    pub entry_count: usize,
    pub verified_signature_count: usize,
    pub bundle_sha256: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpiryTestAlertResultDto {
    pub ok: bool,
    pub message: String,
}

// ---------------------------------------------------------------------------
// Formal Verification Catalog (mirrors `formal/check.py` & Mac `CloudReceiptBundle.swift`)
// ---------------------------------------------------------------------------

pub fn formal_catalog(live_safeguards: LiveSafeguardsDto) -> FormalTrustDto {
    let state_machines = vec![
        FormalSpecDto {
            id: "ModeIsolation".to_string(),
            name: "ModeIsolation.tla".to_string(),
            engine: "Everystate TLA+".to_string(),
            mapped_code: "SecurityProfile · LocalContext".to_string(),
            invariants: vec![
                "ModeLockedAfterFirstTurn".to_string(),
                "NoLocalAccessToCloud".to_string(),
            ],
        },
        FormalSpecDto {
            id: "CloakDoorFailClosed".to_string(),
            name: "CloakDoorFailClosed.tla".to_string(),
            engine: "Everystate TLA+".to_string(),
            mapped_code: "cloak-door · PrivacyShield".to_string(),
            invariants: vec![
                "NoSecretLeakOrSpend".to_string(),
                "NoRawFallbackOnRewriterError".to_string(),
                "NeuralPiiFailClosed".to_string(),
                "NoAliasRestoreInToolArgs".to_string(),
            ],
        },
        FormalSpecDto {
            id: "ZkApiExpiryGuard".to_string(),
            name: "ZkApiExpiryGuard.tla".to_string(),
            engine: "Everystate TLA+".to_string(),
            mapped_code: "CloakChat/ExpiryGuard.swift · guest/pay".to_string(),
            invariants: vec![
                "NoGasShortfallFreeze".to_string(),
                "NoWithdrawWhileTurnActive".to_string(),
                "NoActiveEscrowWhenWithdrawn".to_string(),
            ],
        },
        FormalSpecDto {
            id: "TempoChannel".to_string(),
            name: "TempoChannel.tla".to_string(),
            engine: "Everystate TLA+".to_string(),
            mapped_code: "guest/sender · mpp 0.20.0".to_string(),
            invariants: vec![
                "WithinDeposit".to_string(),
                "SingleSettlement".to_string(),
                "GracePeriodRespected".to_string(),
                "NoSpendAfterClose".to_string(),
            ],
        },
        FormalSpecDto {
            id: "SessionHistoryIsolation".to_string(),
            name: "SessionHistoryIsolation.tla".to_string(),
            engine: "Everystate TLA+".to_string(),
            mapped_code: "guest/runner · cloak-session-guard.ts".to_string(),
            invariants: vec![
                "NoRawSecretInSessionStore".to_string(),
                "NoEncodedRedactionBypass".to_string(),
            ],
        },
        FormalSpecDto {
            id: "GuestFilesystemIsolation".to_string(),
            name: "GuestFilesystemIsolation.tla".to_string(),
            engine: "Everystate TLA+".to_string(),
            mapped_code: "reference/wrapper/sandbox · guest/image/init · guest/runner/main.go"
                .to_string(),
            invariants: vec![
                "WrapperReadOnlyPreserved".to_string(),
                "PayDiskIsolatedFromSandbox".to_string(),
                "NoSymlinkEscapeToProtectedPath".to_string(),
            ],
        },
    ];

    let containment_policies = vec![
        FormalSpecDto {
            id: "GuestBoundaryZ3".to_string(),
            name: "cloak-guest-boundary.yaml (4 Z3 checks)".to_string(),
            engine: "OpenShell Z3 SMT".to_string(),
            mapped_code: "guest/image/init · guest/runner/main.go · reference/wrapper/sandbox"
                .to_string(),
            invariants: vec![
                "ValidCandidateWithinBoundary".to_string(),
                "UnsafeEgressExceedsBoundary".to_string(),
                "UnsafeL4ExfilExceedsBoundary".to_string(),
                "UnsafeRootExceedsBoundary".to_string(),
            ],
        },
        FormalSpecDto {
            id: "GuestReadOnlyBoundaryZ3".to_string(),
            name: "cloak-guest-readonly-boundary.yaml (2 Z3 filesystem checks)".to_string(),
            engine: "OpenShell Z3 SMT".to_string(),
            mapped_code: "reference/wrapper/sandbox · guest/image/init (read_write: [])"
                .to_string(),
            invariants: vec![
                "UnsafeWrapperWriteExceedsBoundary".to_string(),
                "UnsafePayDiskWriteExceedsBoundary".to_string(),
            ],
        },
    ];

    FormalTrustDto {
        tla_model_count: state_machines.len(),
        tla_config_count: 20,
        conformance_check_count: 18,
        z3_evaluated_count: 6,
        z3_unsupported_count: 0,
        z3_summary_note: "6 OpenShell Z3 checks pass in repo CI with zero unsupported outcomes: 4 against cloak-guest-boundary.yaml (valid candidate + network/L4/root rejections) and 2 read-only filesystem write-denial checks against cloak-guest-readonly-boundary.yaml (/opt/cloak/wrapper and /var/lib/cloak-pay). Writable /workspace + /tmp isolation with symlink canonicalization is modeled in GuestFilesystemIsolation.tla.".to_string(),
        scope_disclaimer: "These Everystate TLA+ and OpenShell Z3 specs are verified in the repository's formal/ suite before release, not executed inside this app at runtime. Bounded checks verify stated invariants inside each spec's bounds; they do not prove the entire implementation bug-free or replace an independent security audit.".to_string(),
        state_machines,
        containment_policies,
        live_safeguards,
    }
}

// ---------------------------------------------------------------------------
// On-Disk Build, Signature & Sidecar Inspection
// ---------------------------------------------------------------------------

pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    hex_lower(&Sha256::digest(bytes))
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn embedded_updater_key_fingerprint() -> Option<String> {
    let parsed: Value = serde_json::from_str(TAURI_CONF_JSON).ok()?;
    let pubkey = parsed
        .get("plugins")?
        .get("updater")?
        .get("pubkey")?
        .as_str()?
        .trim();
    if pubkey.is_empty() {
        return None;
    }
    Some(sha256_bytes(pubkey.as_bytes()))
}

pub fn build_verification_commands(
    version: &str,
    exe_path: &str,
    platform: &str,
) -> Vec<VerificationCommandDto> {
    if platform == "windows" {
        let installer = format!("$HOME\\Downloads\\Regents Cloak_{version}_x64-setup.exe");
        vec![
            VerificationCommandDto {
                label: "App fingerprint (PowerShell)".to_string(),
                command: format!("Get-FileHash -Algorithm SHA256 \"{exe_path}\""),
            },
            VerificationCommandDto {
                label: "Installer fingerprint".to_string(),
                command: format!("Get-FileHash -Algorithm SHA256 \"{installer}\""),
            },
            VerificationCommandDto {
                label: "Authenticode signature".to_string(),
                command: format!(
                    "Get-AuthenticodeSignature \"{exe_path}\" | Format-List Status, SignerCertificate, TimeStamperCertificate"
                ),
            },
            VerificationCommandDto {
                label: "Installer signature".to_string(),
                command: format!(
                    "Get-AuthenticodeSignature \"{installer}\" | Format-List Status, SignerCertificate"
                ),
            },
        ]
    } else {
        vec![VerificationCommandDto {
            label: "Binary fingerprint".to_string(),
            command: format!("shasum -a 256 \"{exe_path}\""),
        }]
    }
}

#[cfg(windows)]
pub fn inspect_code_signature(exe_path: &Path) -> CodeSignaturePostureDto {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let ps = match crate::workspace_voice::system_powershell() {
        Ok(path) => path,
        Err(err) => {
            return CodeSignaturePostureDto {
                status: "dev_unverified".to_string(),
                pill_label: "Unavailable".to_string(),
                signer: None,
                thumbprint: None,
                detail: err,
            };
        }
    };

    let script = "\
$ErrorActionPreference = 'Stop'; \
$s = Get-AuthenticodeSignature -LiteralPath $env:CLOAK_VERIFY_TARGET; \
$subj = $null; $thumb = $null; \
if ($null -ne $s.SignerCertificate) { \
  $subj = [string]$s.SignerCertificate.Subject; \
  $thumb = [string]$s.SignerCertificate.Thumbprint \
}; \
[PSCustomObject]@{ \
  status = [string]$s.Status; \
  message = [string]$s.StatusMessage; \
  subject = $subj; \
  thumbprint = $thumb \
} | ConvertTo-Json -Compress";

    let output = Command::new(ps)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            script,
        ])
        .env("CLOAK_VERIFY_TARGET", exe_path)
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            parse_authenticode_json(stdout.trim())
        }
        Ok(out) => CodeSignaturePostureDto {
            status: "dev_unverified".to_string(),
            pill_label: "Check Failed".to_string(),
            signer: None,
            thumbprint: None,
            detail: format!(
                "Get-AuthenticodeSignature exited with {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ),
        },
        Err(err) => CodeSignaturePostureDto {
            status: "dev_unverified".to_string(),
            pill_label: "Unavailable".to_string(),
            signer: None,
            thumbprint: None,
            detail: format!("Couldn't run Get-AuthenticodeSignature: {err}"),
        },
    }
}

#[cfg(not(windows))]
pub fn inspect_code_signature(_exe_path: &Path) -> CodeSignaturePostureDto {
    CodeSignaturePostureDto {
        status: "dev_unverified".to_string(),
        pill_label: "Dev (Non-Windows)".to_string(),
        signer: None,
        thumbprint: None,
        detail: "Windows Authenticode verification runs only on Windows hosts.".to_string(),
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_authenticode_json(raw: &str) -> CodeSignaturePostureDto {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return CodeSignaturePostureDto {
            status: "dev_unverified".to_string(),
            pill_label: "Unparsed".to_string(),
            signer: None,
            thumbprint: None,
            detail: "Could not parse Get-AuthenticodeSignature output.".to_string(),
        };
    };

    let raw_status = val
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("Unknown");
    let message = val
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let signer = val
        .get("subject")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let thumbprint = val
        .get("thumbprint")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    match raw_status {
        "Valid" => CodeSignaturePostureDto {
            status: "signed_valid".to_string(),
            pill_label: "Authenticode Valid".to_string(),
            signer,
            thumbprint,
            detail: if message.is_empty() {
                "Windows verified the Authenticode signature on disk.".to_string()
            } else {
                message
            },
        },
        "NotSigned" => CodeSignaturePostureDto {
            status: "unsigned".to_string(),
            pill_label: "Unsigned (Dev)".to_string(),
            signer: None,
            thumbprint: None,
            detail: if message.is_empty() {
                "Executable has no Authenticode signature (development build).".to_string()
            } else {
                message
            },
        },
        other => CodeSignaturePostureDto {
            status: "invalid".to_string(),
            pill_label: format!("Invalid ({other})"),
            signer,
            thumbprint,
            detail: if message.is_empty() {
                format!("Authenticode verification reported '{other}'.")
            } else {
                message
            },
        },
    }
}

fn inspect_sidecar(name: &str, path: Option<PathBuf>) -> BundledBinaryCheckDto {
    match path {
        Some(p) if p.is_file() => match sha256_file(&p) {
            Ok(digest) => BundledBinaryCheckDto {
                name: name.to_string(),
                present: true,
                path: Some(p.to_string_lossy().into_owned()),
                sha256: Some(digest),
                detail: "Present on disk; SHA-256 computed locally.".to_string(),
            },
            Err(err) => BundledBinaryCheckDto {
                name: name.to_string(),
                present: false,
                path: Some(p.to_string_lossy().into_owned()),
                sha256: None,
                detail: format!("Found but unreadable: {err}"),
            },
        },
        _ => BundledBinaryCheckDto {
            name: name.to_string(),
            present: false,
            path: None,
            sha256: None,
            detail: "Not installed or not bundled in this dev run.".to_string(),
        },
    }
}

pub fn inspect_release(version: String, tor_binary: Option<String>) -> ReleaseTrustDto {
    let platform = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let exe_path_buf = std::env::current_exe().unwrap_or_default();
    let executable_path = exe_path_buf.to_string_lossy().into_owned();
    let binary_sha256 = sha256_file(&exe_path_buf).ok();
    let code_signature = inspect_code_signature(&exe_path_buf);

    let bundled_binaries = vec![
        inspect_sidecar("cloak-near", locate_near_sidecar()),
        inspect_sidecar("cloak-sender", locate_sender_sidecar()),
        inspect_sidecar("llama-server", locate_llama_server()),
        inspect_sidecar("tor", tor_binary.map(PathBuf::from)),
    ];

    let verification_commands = build_verification_commands(&version, &executable_path, platform);

    ReleaseTrustDto {
        version,
        platform: platform.to_string(),
        executable_path,
        binary_sha256,
        code_signature,
        updater_key_fingerprint: embedded_updater_key_fingerprint(),
        pq_key_fingerprint: None,
        bundled_binaries,
        verification_commands,
        github_releases_url: GITHUB_RELEASES_URL.to_string(),
        website_install_url: WEBSITE_INSTALL_URL.to_string(),
    }
}

// ---------------------------------------------------------------------------
// zkAPI Expiry Parsing & Reminder Calculation (mirrors Mac `ExpiryGuard.swift`)
// ---------------------------------------------------------------------------

pub fn extract_zkapi_expiry_ts(view: &Value) -> Option<i64> {
    let candidates = [
        view.pointer("/wallet/note/expiry_ts"),
        view.pointer("/wallet/note/expiryTs"),
        view.pointer("/chain/note/expiry_ts"),
        view.pointer("/chain/note/expiryTs"),
        view.get("expiry_ts"),
        view.get("expiryTs"),
    ];
    for candidate in candidates.into_iter().flatten() {
        if let Some(ts) = candidate.as_i64()
            && ts > 0
        {
            return Some(ts);
        }
        if let Some(ts) = candidate.as_u64()
            && ts > 0
            && let Ok(v) = i64::try_from(ts)
        {
            return Some(v);
        }
    }
    None
}

pub fn compute_expiry_reminders(expiry: DateTime<Utc>, now: DateTime<Utc>) -> Vec<ExpiryReminderDto> {
    let schedule: [(&str, &str, i64); 4] = [
        ("sh.regents.cloak.expiry.10d", "10 days before", 10 * 24),
        ("sh.regents.cloak.expiry.5d", "5 days before", 5 * 24),
        ("sh.regents.cloak.expiry.2d", "2 days before", 2 * 24),
        ("sh.regents.cloak.expiry.1d", "24 hours before", 24),
    ];

    schedule
        .iter()
        .map(|(id, label, hours_before)| {
            let fire_at = expiry - ChronoDuration::hours(*hours_before);
            let status = if now >= expiry {
                "expired"
            } else if now >= fire_at {
                "passed"
            } else {
                "upcoming"
            };
            ExpiryReminderDto {
                id: (*id).to_string(),
                label: (*label).to_string(),
                fire_at: fire_at.to_rfc3339_opts(SecondsFormat::Secs, true),
                status: status.to_string(),
            }
        })
        .collect()
}

pub async fn inspect_expiry_status(runtime: &CloakRuntime) -> ExpiryTrustDto {
    let allows_zkapi = runtime.door_state.config().security_profile().allows_zkapi();
    let vm_status = runtime.hyperv_supervisor.status();
    let vm_running = vm_status.state == VmState::Running && vm_status.zkapi_ready;

    if !allows_zkapi {
        return ExpiryTrustDto {
            allows_zkapi: false,
            vm_running,
            deposit_expires_at: None,
            reminders: Vec::new(),
            background_alerts_supported: false,
            auto_withdraw_supported: false,
            summary: "zkAPI is turned off by your current Allowed connections mode.".to_string(),
        };
    }

    let expiry_ts = if let Some(zkapi) = runtime.current_zkapi_client() {
        zkapi
            .view_deposit(false)
            .await
            .ok()
            .and_then(|view| extract_zkapi_expiry_ts(&view))
    } else {
        None
    };

    if let Some(ts) = expiry_ts
        && let Some(expiry) = DateTime::<Utc>::from_timestamp(ts, 0)
    {
        let now = Utc::now();
        let reminders = compute_expiry_reminders(expiry, now);
        let upcoming = reminders.iter().filter(|r| r.status == "upcoming").count();
        let summary = if now >= expiry {
            format!(
                "Deposit reached its 30-day limit on {}. Withdraw in Private Cloud immediately. Background closed-app alerts and auto-withdraw are not yet implemented on Windows.",
                expiry.to_rfc3339_opts(SecondsFormat::Secs, true)
            )
        } else {
            format!(
                "Deposit expires {}. {upcoming} of 4 reminder milestones remain while Cloak is open. Background closed-app alerts and auto-withdraw are not yet implemented on Windows.",
                expiry.to_rfc3339_opts(SecondsFormat::Secs, true)
            )
        };
        return ExpiryTrustDto {
            allows_zkapi: true,
            vm_running,
            deposit_expires_at: Some(expiry.to_rfc3339_opts(SecondsFormat::Secs, true)),
            reminders,
            background_alerts_supported: false,
            auto_withdraw_supported: false,
            summary,
        };
    }

    let summary = if vm_running {
        "No active zkAPI deposit found in the sealed VM. Cloak tracks the 10, 5, 2 day and 24 hour milestones once a deposit is funded; background closed-app Windows alerts are not yet implemented.".to_string()
    } else {
        "Sealed Linux VM is not running, so Cloak cannot read a zkAPI deposit expiry right now. Start the Hyper-V VM in Private Cloud to check your deposit.".to_string()
    };

    ExpiryTrustDto {
        allows_zkapi: true,
        vm_running,
        deposit_expires_at: None,
        reminders: Vec::new(),
        background_alerts_supported: false,
        auto_withdraw_supported: false,
        summary,
    }
}

#[cfg(windows)]
fn deliver_windows_toast_test() -> ExpiryTestAlertResultDto {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let ps = match crate::workspace_voice::system_powershell() {
        Ok(path) => path,
        Err(err) => {
            return ExpiryTestAlertResultDto {
                ok: false,
                message: err,
            };
        }
    };

    let script = r#"
$ErrorActionPreference = 'Stop'
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null
$xml = New-Object Windows.Data.Xml.Dom.XmlDocument
$xml.LoadXml('<toast><visual><binding template="ToastGeneric"><text>Cloak expiry alerts test</text><text>Windows toast notifications can reach this desktop while Cloak is open.</text></binding></visual></toast>')
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('sh.regents.cloak').Show($toast)
"#;

    match Command::new(ps)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        Ok(out) if out.status.success() => ExpiryTestAlertResultDto {
            ok: true,
            message: "Test notification sent to Windows Notification Center.".to_string(),
        },
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            ExpiryTestAlertResultDto {
                ok: false,
                message: if err.is_empty() {
                    format!("Windows refused the test notification (exit {}).", out.status)
                } else {
                    format!("Couldn't send Windows notification: {err}")
                },
            }
        }
        Err(err) => ExpiryTestAlertResultDto {
            ok: false,
            message: format!("Couldn't invoke Windows notification host: {err}"),
        },
    }
}

#[cfg(not(windows))]
fn deliver_windows_toast_test() -> ExpiryTestAlertResultDto {
    ExpiryTestAlertResultDto {
        ok: false,
        message: "Windows desktop toast alerts are only available on Windows.".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Canonical Cross-Platform CloudReceiptBundle Export & Verification
// ---------------------------------------------------------------------------

fn canonicalize_value(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut sorted: BTreeMap<String, Value> = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k.clone(), canonicalize_value(v));
            }
            let mut out = Map::new();
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize_value).collect()),
        other => other.clone(),
    }
}

pub fn entry_json_from_session_receipt(receipt: &SessionCloudReceiptDto) -> Value {
    let request = &receipt.request;
    let verified = |kind: &str, signed: &NearSignedDto| {
        json!({
            "kind": kind,
            "verified": true,
            "signingAlgo": signed.algorithm,
            "signingAddress": signed.signer_key,
            "requestHash": signed.request_hash,
            "responseHash": signed.response_hash,
            "chatId": signed.completion,
        })
    };

    let mut replaced_kinds = request.masked_kinds.clone();
    replaced_kinds.sort();
    replaced_kinds.dedup();

    let mut entry = json!({
        "receiptID": request.turn_id,
        "sentAt": request.sent_at,
        "providerName": request.route.display_name(),
        "modelName": request.model,
        "destination": request.destination,
        "transport": if request.via_tor { "Tor" } else { "Direct HTTPS" },
        "rewrittenLocally": request.masked_count > 0 || request.secrets_scrubbed > 0,
        "replacementCount": request.masked_count,
        "replacedKinds": replaced_kinds,
        "restoredPlaceholderCount": receipt.restored_count,
        "outgoingTextSHA256": sha256_bytes(request.message.as_bytes()),
        "priorTurnCount": request.earlier_messages / 2,
        "spendingMethod": request.spending_method,
        "spendingDetail": request.spending_detail,
    });

    if let Some(signature) = &receipt.near_signature {
        entry["nearSignature"] = match signature {
            NearSignatureDto::ModelVerified(signed) => verified("provider_tee", signed),
            NearSignatureDto::GatewayVerified(signed) => verified("gateway", signed),
            NearSignatureDto::Unavailable {
                completion: Some(chat_id),
            } => json!({ "kind": "unverified", "verified": false, "chatId": chat_id }),
            NearSignatureDto::Unavailable { completion: None }
            | NearSignatureDto::InvalidBlocked
            | NearSignatureDto::UnavailableBlocked => {
                json!({ "kind": "unverified", "verified": false })
            }
        };
    }

    entry
}

/// Builds a canonical `CloudReceiptBundle` (schemaVersion 1) whose `bundleSHA256`
/// matches both Mac (`CloakChat/CloudReceiptBundle.swift`) and Windows verification.
#[allow(clippy::too_many_arguments)]
pub fn build_receipt_bundle_json(
    receipts: &[SessionCloudReceiptDto],
    release: &str,
    security_profile: &str,
    binary_sha256: Option<&str>,
    updater_key_fingerprint: Option<&str>,
    code_signature_status: Option<&str>,
    tee_attestation: Option<&NearAttestationRecordDto>,
    exported_at: &str,
) -> Result<(Value, String, usize), AppError> {
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for item in receipts {
        if seen.insert(item.request.turn_id.clone()) {
            entries.push(entry_json_from_session_receipt(item));
        }
    }
    let entry_count = entries.len();

    let mut build = Map::new();
    build.insert("release".to_string(), json!(release));
    build.insert("securityProfile".to_string(), json!(security_profile));
    if let Some(sha) = binary_sha256 {
        build.insert("binarySHA256".to_string(), json!(sha));
    }
    if let Some(fp) = updater_key_fingerprint {
        build.insert("updaterKeyFingerprint".to_string(), json!(fp));
    }
    if let Some(sig_status) = code_signature_status {
        build.insert("authenticodeStatus".to_string(), json!(sig_status));
    }

    let mut canonical = Map::new();
    canonical.insert("schemaVersion".to_string(), json!(1));
    canonical.insert("exportedAt".to_string(), json!(exported_at));
    canonical.insert("build".to_string(), Value::Object(build));
    if let Some(att) = tee_attestation {
        let mut att_obj = Map::new();
        att_obj.insert("modelID".to_string(), json!(att.model));
        att_obj.insert("checkedAt".to_string(), json!(att.checked_at));
        if let Some(proto) = &att.tls_protocol {
            att_obj.insert("tlsProtocol".to_string(), json!(proto));
        }
        if let Some(kex) = &att.tls_key_exchange {
            att_obj.insert("tlsKeyExchange".to_string(), json!(kex));
        }
        att_obj.insert("isHybridPostQuantumTLS".to_string(), json!(att.hybrid_pqc));
        canonical.insert("teeAttestation".to_string(), Value::Object(att_obj));
    }
    canonical.insert("entries".to_string(), Value::Array(entries));

    let canonical_value = canonicalize_value(&Value::Object(canonical));
    let canonical_bytes =
        serde_json::to_vec(&canonical_value).map_err(|e| AppError::Storage(e.to_string()))?;
    let digest = sha256_bytes(&canonical_bytes);

    let mut full = match canonical_value {
        Value::Object(map) => map,
        _ => unreachable!("canonical root is always an object"),
    };
    full.insert(
        "redactionPolicy".to_string(),
        json!("Redacted audit metadata only: raw PII originals, secrets, and plaintext prompts are omitted."),
    );
    full.insert("bundleSHA256".to_string(), json!(digest));

    Ok((canonicalize_value(&Value::Object(full)), digest, entry_count))
}

/// Verifies any exported Cloak receipt bundle JSON (Mac or Windows schemaVersion 1).
pub fn verify_trust_receipt_bytes(file_name: &str, bytes: &[u8]) -> VerifyReceiptBundleResultDto {
    let parsed: Value = match serde_json::from_slice(bytes) {
        Ok(v) => v,
        Err(err) => {
            return VerifyReceiptBundleResultDto {
                file_name: file_name.to_string(),
                valid: false,
                digest_matches: false,
                unsupported_schema_version: false,
                schema_version: None,
                release: None,
                entry_count: 0,
                verified_signature_count: 0,
                bundle_sha256: None,
                error: Some(format!("Not a valid JSON receipt bundle: {err}")),
            };
        }
    };

    let Some(obj) = parsed.as_object() else {
        return VerifyReceiptBundleResultDto {
            file_name: file_name.to_string(),
            valid: false,
            digest_matches: false,
            unsupported_schema_version: false,
            schema_version: None,
            release: None,
            entry_count: 0,
            verified_signature_count: 0,
            bundle_sha256: None,
            error: Some("Receipt bundle root must be a JSON object.".to_string()),
        };
    };

    let schema_version = obj.get("schemaVersion").and_then(Value::as_u64);
    let exported_at = obj.get("exportedAt");
    let build = obj.get("build");
    let entries = obj.get("entries").and_then(Value::as_array);
    let claimed_digest = obj
        .get("bundleSHA256")
        .and_then(Value::as_str)
        .map(str::to_string);

    let (Some(schema_ver), Some(exported_at_val), Some(build_val), Some(entries_arr), Some(claimed)) =
        (schema_version, exported_at, build, entries, claimed_digest.clone())
    else {
        return VerifyReceiptBundleResultDto {
            file_name: file_name.to_string(),
            valid: false,
            digest_matches: false,
            unsupported_schema_version: false,
            schema_version,
            release: build
                .and_then(|b| b.get("release"))
                .and_then(Value::as_str)
                .map(str::to_string),
            entry_count: entries.map(|e| e.len()).unwrap_or(0),
            verified_signature_count: 0,
            bundle_sha256: claimed_digest,
            error: Some(
                "Missing required fields (schemaVersion, exportedAt, build, entries, bundleSHA256)."
                    .to_string(),
            ),
        };
    };

    let mut canonical = Map::new();
    canonical.insert("schemaVersion".to_string(), json!(schema_ver));
    canonical.insert("exportedAt".to_string(), exported_at_val.clone());
    canonical.insert("build".to_string(), build_val.clone());
    if let Some(att) = obj.get("teeAttestation")
        && !att.is_null()
    {
        canonical.insert("teeAttestation".to_string(), att.clone());
    }
    canonical.insert("entries".to_string(), Value::Array(entries_arr.clone()));

    let canonical_value = canonicalize_value(&Value::Object(canonical));
    let expected = serde_json::to_vec(&canonical_value)
        .map(|b| sha256_bytes(&b))
        .unwrap_or_default();

    let digest_matches = !claimed.is_empty() && expected == claimed;
    let unsupported_schema_version = schema_ver != 1;
    let valid = digest_matches && !unsupported_schema_version;

    let verified_signature_count = entries_arr
        .iter()
        .filter(|e| {
            e.get("nearSignature")
                .and_then(|s| s.get("verified"))
                .and_then(Value::as_bool)
                == Some(true)
        })
        .count();

    let release = build_val
        .get("release")
        .and_then(Value::as_str)
        .map(str::to_string);

    VerifyReceiptBundleResultDto {
        file_name: file_name.to_string(),
        valid,
        digest_matches,
        unsupported_schema_version,
        schema_version: Some(schema_ver),
        release,
        entry_count: entries_arr.len(),
        verified_signature_count,
        bundle_sha256: Some(claimed),
        error: None,
    }
}

// ---------------------------------------------------------------------------
// Tauri Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_trust_proofs_snapshot(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<TrustProofsSnapshotDto, AppError> {
    let version = app.package_info().version.to_string();
    let cfg = runtime.door_state.config();
    let profile = cfg.security_profile();
    let fw = cfg.firewall_snapshot.clone();
    let tor_status = runtime.tor_manager.status();
    let vm_status = runtime.hyperv_supervisor.status();

    let selected_model = cfg
        .chat_models
        .get(&cloak_core::DoorRoute::Near)
        .cloned()
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_NEAR_MODEL.to_string());

    let (last_proof, receipts) = {
        let guard = runtime
            .trust_state
            .lock()
            .map_err(|_| AppError::StateLock)?;
        (
            guard.last_near_attestation.clone(),
            guard.session_receipts.clone(),
        )
    };

    let tor_running = runtime.tor_manager.socks_addr().is_some();
    let tor_binary = tor_status.binary_path.clone();

    let release = tokio::task::spawn_blocking(move || inspect_release(version, tor_binary))
        .await
        .map_err(|e| AppError::Runtime(format!("Release check worker failed: {e}")))?;

    let hardware = HardwareTrustDto {
        allows_near: profile.allows_near(),
        profile_title: profile.title().to_string(),
        selected_model,
        near_tor: fw.near_tor,
        tor_running,
        near_require_signature: fw.near_require_signature,
        near_sidecar_available: release
            .bundled_binaries
            .iter()
            .any(|b| b.name == "cloak-near" && b.present),
        proof_age_secs: 600,
        last_proof,
    };

    let tor_state = match tor_status.state {
        TorState::Bootstrapped => "running",
        TorState::Starting => "bootstrapping",
        TorState::Failed => "error",
        TorState::Unavailable => "unavailable",
        TorState::Stopped => "stopped",
    }
    .to_string();

    let vm_state = match vm_status.state {
        VmState::Running => "running",
        VmState::Starting => "starting",
        VmState::Unavailable => "unavailable",
        VmState::Stopped => "stopped",
    }
    .to_string();

    let formal = formal_catalog(LiveSafeguardsDto {
        firewall_level: cloak_core::FirewallLevel::detect(&fw).title().to_string(),
        block_secrets: fw.block_secrets,
        mask_entities: fw.mask_entities,
        neural_pii: false,
        vm_state,
        vm_summary: vm_status.summary,
        tor_state,
        tor_bootstrap_percent: tor_status.bootstrap_percent,
    });

    let expiry = inspect_expiry_status(runtime.inner()).await;

    Ok(TrustProofsSnapshotDto {
        profile_title: profile.title().to_string(),
        security_profile: format!("{profile:?}"),
        hardware,
        release,
        formal,
        expiry,
        receipts,
    })
}

#[tauri::command]
pub async fn export_trust_receipt_bundle(
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<Option<ExportTrustBundleResultDto>, AppError> {
    let version = app.package_info().version.to_string();
    let cfg = runtime.door_state.config();
    let profile_title = cfg.security_profile().title().to_string();
    let tor_binary = runtime.tor_manager.status().binary_path;

    let (receipts, last_proof) = {
        let guard = runtime
            .trust_state
            .lock()
            .map_err(|_| AppError::StateLock)?;
        (
            guard.session_receipts.clone(),
            guard.last_near_attestation.clone(),
        )
    };

    let release_info =
        tokio::task::spawn_blocking(move || inspect_release(version, tor_binary))
            .await
            .map_err(|e| AppError::Runtime(format!("Release check worker failed: {e}")))?;

    let now = Utc::now();
    let exported_at = now.to_rfc3339_opts(SecondsFormat::Secs, true);
    let stamp = exported_at.replace(':', "-");
    let file_name = format!("cloak-trust-receipts-{stamp}.json");

    let (bundle, digest, entry_count) = build_receipt_bundle_json(
        &receipts,
        &release_info.version,
        &profile_title,
        release_info.binary_sha256.as_deref(),
        release_info.updater_key_fingerprint.as_deref(),
        Some(&release_info.code_signature.status),
        last_proof.as_ref(),
        &exported_at,
    )?;

    let bytes = serde_json::to_vec_pretty(&bundle).map_err(|e| AppError::Storage(e.to_string()))?;

    tokio::task::spawn_blocking(move || {
        let dialog = app
            .dialog()
            .file()
            .set_title("Export Trust Receipts")
            .set_file_name(file_name)
            .add_filter("Receipt Bundle", &["json"]);
        let Some(path) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let path = path
            .into_path()
            .map_err(|e| AppError::Storage(e.to_string()))?;
        storage::write_owner_only_atomically(&path, &bytes)
            .map_err(|e| AppError::Storage(e.to_string()))?;
        let saved_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("receipts.json")
            .to_string();
        Ok(Some(ExportTrustBundleResultDto {
            file_name: saved_name,
            bundle_sha256: digest,
            entry_count,
        }))
    })
    .await
    .map_err(|_| AppError::Storage("Saving the receipt bundle was interrupted.".to_string()))?
}

#[tauri::command]
pub async fn verify_trust_receipt_file(
    app: AppHandle,
) -> Result<Option<VerifyReceiptBundleResultDto>, AppError> {
    tokio::task::spawn_blocking(move || {
        let dialog = app
            .dialog()
            .file()
            .set_title("Verify Receipt Bundle")
            .add_filter("Receipt Bundle", &["json"]);
        let Some(path) = dialog.blocking_pick_file() else {
            return Ok(None);
        };
        let path = path
            .into_path()
            .map_err(|e| AppError::Storage(e.to_string()))?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("receipts.json")
            .to_string();
        let bytes = std::fs::read(&path).map_err(|e| AppError::Storage(e.to_string()))?;
        Ok(Some(verify_trust_receipt_bytes(&file_name, &bytes)))
    })
    .await
    .map_err(|_| AppError::Storage("Verifying the receipt bundle was interrupted.".to_string()))?
}

#[tauri::command]
pub async fn send_expiry_test_alert() -> Result<ExpiryTestAlertResultDto, AppError> {
    tokio::task::spawn_blocking(deliver_windows_toast_test)
        .await
        .map_err(|e| AppError::Runtime(format!("Notification test worker failed: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::DoorRoute;

    fn sample_receipt(raw_secret: &str) -> SessionCloudReceiptDto {
        SessionCloudReceiptDto {
            request: SentRequestDto {
                turn_id: "11111111-2222-3333-4444-555555555555".to_string(),
                sent_at: "2026-12-05T20:00:00Z".to_string(),
                route: DoorRoute::Near,
                model: "Qwen/Qwen3.8-27B".to_string(),
                destination: "cloud-api.near.ai".to_string(),
                via_tor: true,
                message: "Email [EMAIL 1] about project".to_string(),
                masked_count: 1,
                masked_kinds: vec!["EMAIL".to_string()],
                secrets_scrubbed: 0,
                secret_kinds: Vec::new(),
                earlier_messages: 2,
                note_files: Vec::new(),
                spending_method: "NEAR API key".to_string(),
                spending_detail: format!("Billed to NEAR (not {raw_secret})"),
            },
            near_signature: Some(NearSignatureDto::ModelVerified(NearSignedDto {
                completion: "chatcmpl-123".to_string(),
                algorithm: "ed25519".to_string(),
                signer_key: "ed25519:abc".to_string(),
                request_hash: "reqhash".to_string(),
                response_hash: "resphash".to_string(),
            })),
            restored_count: 1,
        }
    }

    #[test]
    fn canonical_bundle_roundtrip_and_tamper_detection() {
        let mut receipt = sample_receipt("clean");
        receipt.request.spending_detail = "Billed to NEAR API key".to_string();
        let proof = NearAttestationRecordDto {
            model: "Qwen/Qwen3.8-27B".to_string(),
            checked_at: "2026-12-05T19:59:00Z".to_string(),
            model_servers: 1,
            gpus: 8,
            model_key_fingerprint: "abcdef0123456789…".to_string(),
            gateway_tls_sha256: "0123456789abcdef…".to_string(),
            tls_protocol: Some("TLS 1.3".to_string()),
            tls_key_exchange: Some("X25519MLKEM768".to_string()),
            hybrid_pqc: true,
            route_label: "Tor".to_string(),
            summary: "Verified".to_string(),
        };

        let (bundle, digest, count) = build_receipt_bundle_json(
            &[receipt.clone(), receipt],
            "0.6.4",
            "Cloud allowed",
            Some("deadbeef"),
            Some("feedface"),
            Some("signed_valid"),
            Some(&proof),
            "2026-12-05T20:01:00Z",
        )
        .expect("build bundle");

        assert_eq!(count, 1, "duplicate turn_id must deduplicate");
        let pretty = serde_json::to_vec_pretty(&bundle).expect("serialize");
        let raw_text = String::from_utf8(pretty.clone()).unwrap();
        assert!(!raw_text.contains("Email [EMAIL 1]"), "never exports plaintext wire prompt");

        let ok = verify_trust_receipt_bytes("receipts.json", &pretty);
        assert!(ok.valid);
        assert!(ok.digest_matches);
        assert!(!ok.unsupported_schema_version);
        assert_eq!(ok.entry_count, 1);
        assert_eq!(ok.verified_signature_count, 1);
        assert_eq!(ok.bundle_sha256.as_deref(), Some(digest.as_str()));

        // Modify 1 field and verify SHA-256 tamper detection fails cleanly.
        let tampered = raw_text.replace("\"replacementCount\": 1", "\"replacementCount\": 0");
        assert_ne!(tampered, raw_text);
        let bad = verify_trust_receipt_bytes("tampered.json", tampered.as_bytes());
        assert!(!bad.valid);
        assert!(!bad.digest_matches);
    }

    #[test]
    fn verifies_mac_exported_bundle_format() {
        // Exact canonical shape produced by Swift `CloudReceiptBundleExporter`.
        let canonical = json!({
            "build": {
                "appleCDHash": "e8d1d885569167f2fcd6e93217f4d66f3e9cf35d",
                "binarySHA256": "6c83abc132644423c307d9a2da938e8e21603067083ee83351ce4f78268cc8ed",
                "release": "0.6.11",
                "securityProfile": "All modes"
            },
            "entries": [],
            "exportedAt": "2026-12-05T23:48:14Z",
            "schemaVersion": 1,
            "teeAttestation": {
                "checkedAt": "2026-12-05T23:46:56Z",
                "isHybridPostQuantumTLS": true,
                "modelID": "Qwen/Qwen3.8-27B",
                "tlsKeyExchange": "X25519MLKEM768",
                "tlsProtocol": "TLS 1.3"
            }
        });
        let digest = sha256_bytes(&serde_json::to_vec(&canonicalize_value(&canonical)).unwrap());
        let mut full = canonical.as_object().unwrap().clone();
        full.insert("bundleSHA256".to_string(), json!(digest));
        full.insert("redactionPolicy".to_string(), json!("Redacted"));
        let bytes = serde_json::to_vec_pretty(&Value::Object(full)).unwrap();

        let res = verify_trust_receipt_bytes("mac-export.json", &bytes);
        assert!(res.valid, "Mac-exported bundle must verify identically on Windows");
        assert_eq!(res.release.as_deref(), Some("0.6.11"));
    }

    #[test]
    fn parses_authenticode_statuses_honestly() {
        let valid = parse_authenticode_json(
            r#"{"status":"Valid","message":"Signature verified.","subject":"CN=Regents AI","thumbprint":"AABB"}"#,
        );
        assert_eq!(valid.status, "signed_valid");
        assert_eq!(valid.thumbprint.as_deref(), Some("aabb"));

        let unsigned = parse_authenticode_json(
            r#"{"status":"NotSigned","message":"The file is not digitally signed.","subject":null,"thumbprint":null}"#,
        );
        assert_eq!(unsigned.status, "unsigned");
        assert_eq!(unsigned.pill_label, "Unsigned (Dev)");

        let tampered = parse_authenticode_json(
            r#"{"status":"HashMismatch","message":"Hash mismatch.","subject":"CN=Regents AI","thumbprint":"AABB"}"#,
        );
        assert_eq!(tampered.status, "invalid");
        assert!(tampered.pill_label.contains("HashMismatch"));
    }

    #[test]
    fn formal_catalog_matches_resolved_formal_suite() {
        let catalog = formal_catalog(LiveSafeguardsDto {
            firewall_level: "Standard".to_string(),
            block_secrets: true,
            mask_entities: true,
            neural_pii: false,
            vm_state: "stopped".to_string(),
            vm_summary: "Stopped".to_string(),
            tor_state: "stopped".to_string(),
            tor_bootstrap_percent: 0,
        });
        assert_eq!(catalog.tla_model_count, 6);
        assert_eq!(catalog.tla_config_count, 20);
        assert_eq!(catalog.conformance_check_count, 18);
        assert_eq!(catalog.z3_evaluated_count, 6);
        assert_eq!(catalog.z3_unsupported_count, 0);
        assert!(catalog.state_machines.iter().any(|m| m.id == "GuestFilesystemIsolation"));
        assert!(catalog.scope_disclaimer.contains("not executed inside this app"));
    }

    #[test]
    fn extracts_zkapi_expiry_and_computes_four_milestones() {
        let view = json!({
            "wallet": { "has_note": true, "note": { "note_id": 1, "expiry_ts": 1_800_000_000 } }
        });
        let ts = extract_zkapi_expiry_ts(&view).expect("extract expiry_ts");
        assert_eq!(ts, 1_800_000_000);
        let expiry = DateTime::<Utc>::from_timestamp(ts, 0).unwrap();
        let now = expiry - ChronoDuration::days(12);
        let reminders = compute_expiry_reminders(expiry, now);
        assert_eq!(reminders.len(), 4);
        assert!(reminders.iter().all(|r| r.status == "upcoming"));

        let near = expiry - ChronoDuration::days(3);
        let reminders_near = compute_expiry_reminders(expiry, near);
        assert_eq!(reminders_near.iter().filter(|r| r.status == "upcoming").count(), 2);
    }

    #[test]
    fn embedded_updater_key_fingerprint_is_computed_from_tauri_conf() {
        let fp = embedded_updater_key_fingerprint().expect("tauri.conf.json updater pubkey");
        assert_eq!(fp.len(), 64);
    }

    #[test]
    fn windows_verification_commands_use_powershell_and_version() {
        let cmds = build_verification_commands("0.6.4", r"C:\Program Files\Regents Cloak\regents-cloak.exe", "windows");
        assert_eq!(cmds.len(), 4);
        assert!(cmds[0].command.contains("Get-FileHash -Algorithm SHA256"));
        assert!(cmds[1].command.contains("Regents Cloak_0.6.4_x64-setup.exe"));
        assert!(cmds[2].command.contains("Get-AuthenticodeSignature"));
    }

    #[test]
    fn trust_session_state_records_deduplicates_and_clears_sensitive_attestation() {
        let mut state = TrustSessionState::default();
        let proof = NearAttestationProof {
            passed_at: 1_800_000_000,
            model_servers: 2,
            gpus: 8,
            model_key: "0123456789abcdef0123456789abcdef".to_string(),
            gateway_tls_key_sha256: "fedcba9876543210fedcba9876543210".to_string(),
            tls_protocol: Some("TLSv1.3".to_string()),
            tls_cipher_suite: Some("TLS_AES_256_GCM_SHA384".to_string()),
            tls_key_exchange: Some("X25519MLKEM768".to_string()),
            hybrid_pqc: true,
        };
        state.record_near_proof("Qwen/Qwen3.8-27B", &proof, true);
        let rec = state
            .last_near_attestation
            .as_ref()
            .expect("near attestation recorded");
        assert_eq!(rec.route_label, "Tor");
        assert_eq!(rec.model_key_fingerprint, "0123456789abcdef…");
        assert_eq!(rec.gateway_tls_sha256, "fedcba9876543210…");
        assert!(rec.hybrid_pqc);

        let r1 = sample_receipt("clean");
        state.record_sent_receipt(r1.request.clone(), r1.near_signature.clone(), 1);
        assert_eq!(state.session_receipts.len(), 1);
        // Same turn_id updates in place rather than duplicating.
        state.record_sent_receipt(r1.request.clone(), r1.near_signature.clone(), 2);
        assert_eq!(state.session_receipts.len(), 1);
        assert_eq!(state.session_receipts[0].restored_count, 2);

        // Switching to Local Only clears last NEAR attestation without losing already-recorded audit receipts.
        state.clear_sensitive_state();
        assert!(state.last_near_attestation.is_none());
        assert_eq!(state.session_receipts.len(), 1);
    }
}
