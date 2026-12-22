//! Cryptographic gateway policy parser, transparency-log cross-verifier,
//! and `blackthorn verify --json` report parser.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{BLACKTHORN_PINNED_MPC_PARTIES, BlackthornError, sigstore};

const POLICY_HASH_DOMAIN_PREFIX: &[u8] = b"bllm gateway policy v1\0";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackthornPolicySummary {
    pub policy_sha256: String,
    pub gpu_root_sha384: String,
    pub secret_label: Option<String>,
    pub requires_measurements: bool,
    pub pinned_program_writes: usize,
    pub pinned_launch_writes: usize,
    pub model_weights_sha256: Option<String>,
    pub memory_region_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackthornTransparencyStatement {
    pub format: String,
    pub policy_sha256: String,
    pub parties: Vec<String>,
    pub hosts: Vec<String>,
    pub models: Vec<String>,
    #[serde(default)]
    pub model_names: BTreeMap<String, String>,
    pub source_revision: Option<String>,
    pub released: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackthornVerifyCheck {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackthornCliVerifyReport {
    pub verified: bool,
    pub checks: Vec<BlackthornVerifyCheck>,
    pub gpu_device_name: Option<String>,
    pub driver_version: Option<String>,
    pub vbios_version: Option<String>,
    pub policy_sha256: Option<String>,
    pub rekor_index: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlackthornAttestationBundle {
    pub verified: bool,
    pub verified_at: String,
    pub host: String,
    pub via_tor: bool,
    pub cpu_tee_in_trust_chain: bool,
    pub trust_model_summary: String,
    pub policy: BlackthornPolicySummary,
    pub transparency_logged: bool,
    pub transparency_release_date: Option<String>,
    pub transparency_source_revision: Option<String>,
    pub transparency_model_name: Option<String>,
    #[serde(default)]
    pub sigstore_verified: bool,
    #[serde(default)]
    pub sigstore_signer: Option<String>,
    pub rekor_log_index: Option<i64>,
    pub rekor_integrated_time: Option<i64>,
    pub mpc_party_count: usize,
    pub mpc_roster_matches_pinned: bool,
    pub checks: Vec<BlackthornVerifyCheck>,
    pub cli_checks: Vec<BlackthornVerifyCheck>,
    #[serde(default)]
    pub cli_gpu_device: Option<String>,
    #[serde(default)]
    pub cli_driver_version: Option<String>,
    #[serde(default)]
    pub cli_vbios_version: Option<String>,
    pub summary: String,
}

/// Computes the exact SHA-256 digest Arcium MPC parties sign over `policy.txt`:
/// `SHA-256("bllm gateway policy v1\0" || policy_txt)`.
pub fn compute_policy_sha256(policy_txt: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(POLICY_HASH_DOMAIN_PREFIX);
    hasher.update(policy_txt);
    hex::encode(hasher.finalize())
}

fn is_hex_len(raw: &str, expected_len: usize) -> bool {
    raw.len() == expected_len && raw.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Parses `GET /v1/attestation/policy` plain-text format into a structured summary.
pub fn parse_gateway_policy(policy_txt: &str) -> Result<BlackthornPolicySummary, BlackthornError> {
    if policy_txt.trim().is_empty() {
        return Err(BlackthornError::PolicyParseError(
            "Blackthorn gateway policy text is empty.".into(),
        ));
    }
    let mut gpu_root: Option<String> = None;
    let mut secret_label: Option<String> = None;
    let mut requires_measurements = false;
    let mut pinned_program_writes = 0usize;
    let mut pinned_launch_writes = 0usize;
    let mut model_weights_sha256: Option<String> = None;
    let mut memory_region_count = 0usize;

    for raw_line in policy_txt.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "measurements" {
            requires_measurements = true;
            continue;
        }
        if let Some(val) = line.strip_prefix("root=") {
            if gpu_root.is_some() {
                return Err(BlackthornError::PolicyParseError(
                    "Blackthorn policy contains a duplicate `root=` digest.".into(),
                ));
            }
            let trimmed = val.trim().to_ascii_lowercase();
            if !is_hex_len(&trimmed, 96) {
                return Err(BlackthornError::PolicyParseError(
                    "Blackthorn policy `root=` must be a 96-hex SHA-384 GPU identity digest."
                        .into(),
                ));
            }
            gpu_root = Some(trimmed);
        } else if let Some(val) = line.strip_prefix("secret=") {
            secret_label = val.rsplit(':').next().map(|s| s.trim().to_string());
        } else if let Some(val) = line.strip_prefix("program=") {
            let Some((_, digest)) = val.split_once(':') else {
                return Err(BlackthornError::PolicyParseError(
                    "Blackthorn policy `program=` line must use `addr:sha256` format.".into(),
                ));
            };
            if !is_hex_len(digest.trim(), 64) {
                return Err(BlackthornError::PolicyParseError(
                    "Blackthorn policy contains a malformed `program=` SHA-256 digest.".into(),
                ));
            }
            pinned_program_writes += 1;
        } else if let Some(val) = line.strip_prefix("launch=") {
            let Some((_, digest)) = val.split_once(':') else {
                return Err(BlackthornError::PolicyParseError(
                    "Blackthorn policy `launch=` line must use `addr:sha256` format.".into(),
                ));
            };
            if !is_hex_len(digest.trim(), 64) {
                return Err(BlackthornError::PolicyParseError(
                    "Blackthorn policy contains a malformed `launch=` SHA-256 digest.".into(),
                ));
            }
            pinned_launch_writes += 1;
        } else if let Some(val) = line.strip_prefix("model=") {
            if model_weights_sha256.is_some() {
                return Err(BlackthornError::PolicyParseError(
                    "Blackthorn policy contains a duplicate `model=` digest.".into(),
                ));
            }
            let trimmed = val.trim().to_ascii_lowercase();
            if !is_hex_len(&trimmed, 64) {
                return Err(BlackthornError::PolicyParseError(
                    "Blackthorn policy `model=` must be a 64-hex SHA-256 weights tree digest."
                        .into(),
                ));
            }
            model_weights_sha256 = Some(trimmed);
        } else if line.contains(':') && line.contains('=') {
            memory_region_count += 1;
        }
    }

    let Some(gpu_root_sha384) = gpu_root else {
        return Err(BlackthornError::PolicyParseError(
            "Blackthorn gateway policy is missing its pinned GPU `root=` digest.".into(),
        ));
    };

    Ok(BlackthornPolicySummary {
        policy_sha256: compute_policy_sha256(policy_txt.as_bytes()),
        gpu_root_sha384,
        secret_label,
        requires_measurements,
        pinned_program_writes,
        pinned_launch_writes,
        model_weights_sha256,
        memory_region_count,
    })
}

fn extract_rekor_metadata(raw: &str) -> Option<(Option<i64>, Option<i64>)> {
    let val = serde_json::from_str::<Value>(raw).ok()?;
    val.as_object()?;
    let entry = val
        .pointer("/verificationMaterial/tlogEntries/0")
        .or_else(|| val.pointer("/tlogEntries/0"));
    Some((
        entry.and_then(|e| sigstore::as_i64(&e["logIndex"])),
        entry.and_then(|e| sigstore::as_i64(&e["integratedTime"])),
    ))
}

/// Cross-verifies a live Blackthorn policy against `arcium-hq/blackthorn-transparency`'s
/// `statement.json`, optional Sigstore proof, expected host, and pinned MPC roster.
pub fn verify_policy_against_transparency(
    policy_txt: &str,
    statement_json: &str,
    sigstore_json: Option<&str>,
    expected_host: &str,
    pinned_parties: Option<&[&str]>,
    via_tor: bool,
    verified_at: String,
) -> Result<BlackthornAttestationBundle, BlackthornError> {
    let policy = parse_gateway_policy(policy_txt)?;
    let raw_stmt: Value = serde_json::from_str(statement_json).map_err(|e| {
        BlackthornError::VerificationFailed(format!(
            "Invalid Blackthorn transparency statement JSON: {e}"
        ))
    })?;
    let stmt = BlackthornTransparencyStatement {
        format: raw_stmt
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        policy_sha256: raw_stmt
            .get("policy_sha256")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase(),
        parties: raw_stmt
            .get("parties")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default(),
        hosts: raw_stmt
            .get("hosts")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        models: raw_stmt
            .get("models")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default(),
        model_names: raw_stmt
            .get("model_names")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| {
                        v.as_str().map(|s| (k.to_ascii_lowercase(), s.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        source_revision: raw_stmt
            .get("source_revision")
            .and_then(Value::as_str)
            .map(str::to_string),
        released: raw_stmt
            .get("released")
            .and_then(Value::as_str)
            .map(str::to_string),
    };

    let expected_parties: Vec<String> = pinned_parties
        .unwrap_or(&BLACKTHORN_PINNED_MPC_PARTIES)
        .iter()
        .map(|p| p.to_ascii_lowercase())
        .collect();

    let format_ok = stmt.format == "blackthorn-release/1";
    let digest_ok = stmt.policy_sha256 == policy.policy_sha256;
    let host_ok = stmt
        .hosts
        .iter()
        .any(|h| h.eq_ignore_ascii_case(expected_host));
    let mut actual_sorted = stmt.parties.clone();
    actual_sorted.sort();
    let mut expected_sorted = expected_parties.clone();
    expected_sorted.sort();
    let roster_ok = !actual_sorted.is_empty() && actual_sorted == expected_sorted;
    let model_ok = match &policy.model_weights_sha256 {
        Some(m) => stmt.models.iter().any(|s| s == m),
        None => false,
    };
    let engine_writes_ok = policy.pinned_program_writes > 0 && policy.pinned_launch_writes > 0;
    let full_bundle = sigstore_json.is_some_and(sigstore::is_full_sigstore_bundle);
    // Only parsed metadata can skip proof verification. A truncated bundle must still fail.
    let metadata = sigstore_json
        .filter(|_| !full_bundle)
        .and_then(extract_rekor_metadata);
    let proof = sigstore_json.filter(|_| metadata.is_none());
    let mut sigstore_signer = None;
    let (mut rekor_log_index, mut rekor_integrated_time) = metadata.unwrap_or_default();
    let released = stmt.released.as_deref().unwrap_or("unknown");
    let sigstore_detail = if !format_ok || !digest_ok {
        "Statement format or policy digest mismatch. Sigstore verification skipped.".into()
    } else if let Some(raw) = proof {
        match sigstore::verify_sigstore_bundle(statement_json.as_bytes(), raw) {
            Ok(verified) => {
                sigstore_signer = Some(verified.signer_uri);
                rekor_log_index = Some(verified.log_index);
                rekor_integrated_time = Some(verified.integrated_time);
                format!(
                    "Rekor #{} (released {released}) · Fulcio signature, Merkle proof and checkpoint verified.",
                    verified.log_index
                )
            }
            Err(err) => format!("Sigstore verification failed: {err}"),
        }
    } else if let Some(index) = rekor_log_index {
        format!("Unverified entry #{index} (released {released}) — JSON metadata only.")
    } else {
        "Statement digest matched. No Sigstore proof was supplied.".into()
    };
    let sigstore_verified = sigstore_signer.is_some();
    let full_bundle_failed = proof.is_some() && !sigstore_verified;

    let transparency_model_name = policy
        .model_weights_sha256
        .as_ref()
        .and_then(|d| stmt.model_names.get(d).cloned());

    let checks = vec![
        BlackthornVerifyCheck {
            name: "Gateway policy digest".into(),
            ok: digest_ok,
            detail: format!(
                "SHA-256 {} ({} program + {} launch pinned writes)",
                &policy.policy_sha256[..12],
                policy.pinned_program_writes,
                policy.pinned_launch_writes
            ),
        },
        BlackthornVerifyCheck {
            name: "MPC party roster".into(),
            ok: roster_ok,
            detail: if roster_ok {
                format!(
                    "All {} Ed25519 MPC parties match pinned Arcium roster (no CPU TEE)",
                    stmt.parties.len()
                )
            } else {
                format!(
                    "Statement listed {} MPC parties that differ from pinned roster",
                    stmt.parties.len()
                )
            },
        },
        BlackthornVerifyCheck {
            name: "Host pinning".into(),
            ok: host_ok,
            detail: if host_ok {
                format!("Host {expected_host} authorized in transparency statement")
            } else {
                format!("Host {expected_host} not listed in statement hosts")
            },
        },
        BlackthornVerifyCheck {
            name: "GPU firmware measurements".into(),
            ok: policy.requires_measurements && engine_writes_ok,
            detail: format!(
                "GPU root {}… · measurements required: {}",
                &policy.gpu_root_sha384[..12],
                policy.requires_measurements
            ),
        },
        BlackthornVerifyCheck {
            name: "Model weights binding".into(),
            ok: model_ok,
            detail: match (&policy.model_weights_sha256, &transparency_model_name) {
                (Some(d), Some(name)) => format!("{name} (sha256 tree {}…)", &d[..12]),
                (Some(d), None) => format!("Weights digest {}…", &d[..12]),
                (None, _) => "Policy did not pin a model weights digest".into(),
            },
        },
        BlackthornVerifyCheck {
            name: "Statement format".into(),
            ok: format_ok,
            detail: if format_ok {
                "Matches expected `blackthorn-release/1` schema".into()
            } else {
                format!(
                    "Unexpected statement format `{}` (expected `blackthorn-release/1`)",
                    stmt.format
                )
            },
        },
        BlackthornVerifyCheck {
            name: "Sigstore Rekor bundle".into(),
            ok: sigstore_verified,
            detail: sigstore_detail,
        },
    ];

    let all_core_ok = format_ok
        && digest_ok
        && !full_bundle_failed
        && host_ok
        && roster_ok
        && model_ok
        && policy.requires_measurements
        && engine_writes_ok;
    let trust_model_summary = if sigstore_verified {
        "Sigstore verified the Fulcio signer and Rekor proof. Blackthorn uses NVIDIA GPU CC and 3-party MPC with no CPU TEE."
    } else {
        "No verified Sigstore proof. Blackthorn uses NVIDIA GPU CC and 3-party MPC with no CPU TEE."
    };
    let summary = if sigstore_verified && all_core_ok {
        format!(
            "Policy and Sigstore proof verified (Fulcio and Rekor) · NVIDIA GPU CC + 3-party MPC, no CPU TEE · {}",
            transparency_model_name
                .as_deref()
                .unwrap_or("pinned weights")
        )
    } else if sigstore_verified {
        "Sigstore verified the Fulcio signer and Rekor proof, but the gateway policy checks failed."
            .into()
    } else if all_core_ok {
        format!(
            "Policy digest & statement.json matched ({}-party MPC, {}…) · {}",
            stmt.parties.len(),
            &policy.policy_sha256[..10],
            transparency_model_name
                .as_deref()
                .unwrap_or("pinned weights")
        )
    } else {
        "Blackthorn policy verification failed.".into()
    };

    Ok(BlackthornAttestationBundle {
        verified: all_core_ok,
        verified_at,
        host: expected_host.to_string(),
        via_tor,
        cpu_tee_in_trust_chain: false,
        trust_model_summary: trust_model_summary.into(),
        policy,
        transparency_logged: format_ok && digest_ok && !full_bundle_failed,
        transparency_release_date: stmt.released,
        transparency_source_revision: stmt.source_revision,
        transparency_model_name,
        sigstore_verified,
        sigstore_signer,
        rekor_log_index,
        rekor_integrated_time,
        mpc_party_count: stmt.parties.len(),
        mpc_roster_matches_pinned: roster_ok,
        checks,
        cli_checks: Vec::new(),
        cli_gpu_device: None,
        cli_driver_version: None,
        cli_vbios_version: None,
        summary,
    })
}

/// Parses structured `blackthorn verify --json` CLI output into check items.
pub fn parse_blackthorn_cli_verify_json(
    raw: &str,
) -> Result<Vec<BlackthornVerifyCheck>, BlackthornError> {
    parse_blackthorn_cli_verify_report(raw).map(|report| report.checks)
}

pub fn parse_blackthorn_cli_verify_report(
    raw: &str,
) -> Result<BlackthornCliVerifyReport, BlackthornError> {
    let val: Value = serde_json::from_str(raw.trim()).map_err(|e| {
        BlackthornError::VerificationFailed(format!("Could not parse blackthorn verify JSON: {e}"))
    })?;
    let mut checks = Vec::new();
    if let Some(arr) = val
        .get("checks")
        .and_then(Value::as_array)
        .or_else(|| val.as_array())
    {
        for item in arr {
            let name = item
                .get("title")
                .or_else(|| item.get("name"))
                .or_else(|| item.get("check"))
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("Check")
                .to_string();
            let ok = item
                .get("ok")
                .and_then(Value::as_bool)
                .or_else(|| {
                    item.get("status")
                        .and_then(Value::as_str)
                        .map(|s| s.eq_ignore_ascii_case("ok") || s.eq_ignore_ascii_case("pass"))
                })
                .unwrap_or(false);
            let detail = item
                .get("detail")
                .or_else(|| item.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            checks.push(BlackthornVerifyCheck { name, ok, detail });
        }
    }
    if checks.is_empty() {
        return Err(BlackthornError::VerificationFailed(
            "blackthorn verify --json returned no check entries.".into(),
        ));
    }
    let verified = match val.get("verified") {
        Some(value) => value.as_bool().ok_or_else(|| {
            BlackthornError::VerificationFailed("Invalid Blackthorn verification result.".into())
        })?,
        None => checks.iter().all(|check| check.ok),
    };
    let field = |path: &str| {
        val.pointer(path)
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    Ok(BlackthornCliVerifyReport {
        verified,
        checks,
        gpu_device_name: field("/gpu/device_name")
            .or_else(|| field("/gpu/chip"))
            .or_else(|| field("/gpu/device")),
        driver_version: field("/measurements/driver_version"),
        vbios_version: field("/measurements/vbios_version"),
        policy_sha256: field("/policy/sha256"),
        rekor_index: val.pointer("/log/rekor_index").and_then(sigstore::as_i64),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_LIVE_POLICY: &str = concat!(
        "root=3c6b2801eb8488ae97eb574d35e075b74880398a01762e926ffb68ebc80badd707839f00a9e8d19a83098fa49416d364\n",
        "reveal=Lce01_h2d_user\n",
        "aaaa19000:aaaa19400=program\n",
        "aaaac0000:aaac02000=program\n",
        "aaac02000:aaac20000=data\n",
        "aaac20000:aaac22000=bulk-gpfifo:1\n",
        "aaac22000:aaac22080=data\n",
        "aaac22080:aaac22090=userd:aaac20000\n",
        "aaac22090:aaad01000=data\n",
        "aaaa00000:aaaa00040=data\n",
        "aaaa10000:aaaa10010=program\n",
        "aaaa18080:aaaa18090=program\n",
        "aaaa1c000:aaaa1c010=bulk-sem:1\n",
        "aaac04000:aaac05008=src:0\n",
        "aaac08000:aaac09008=src:0\n",
        "aaae00000:aaae01000=push:0\n",
        "aaae10000:aaae20000=bulk-push:1\n",
        "bbbb1b000:bbbb1b010=data\n",
        "4000000000:4dcd000000=bulk:1\n",
        "bbbb1a000:bbbb1a010=data\n",
        "secret=aaac02000:48:9:32:blackthorn-app-key-v1\n",
        "measurements\n",
        "program=aaaac0000:abc7e09606d46b0bc0977e311dde60a163289d34eb17385ebccd79b4be45960c\n",
        "program=aaab00000:e34676fa0ea15e3c18744d14354424f6f727740eb2d4cbab302e7827e2b933ad\n",
        "program=aaab40000:f162944772b0d25c1be8afb7fb404324d57ed2c8d3709e4f4ad3c4b6719a2d46\n",
        "program=aaab80000:d2c528d5452b5f97ef74e8d6ab03e016b3e35b12dd5209106a0ca08b5497f25b\n",
        "program=aaabc0000:c048621432c5133133c63c3a310bfd08c63ef559dff1777659f0c43edba21cfd\n",
        "program=aaac00000:d2de4b2774ffb3c24da14d1c7f0eb6c2b0800e93aafa792294942982cc76d990\n",
        "program=aaac00800:5fb2933335fa1d261a68d83cd865444111235044cd61ae9a20d368993daf7827\n",
        "program=aaac01000:c85525462fdcf30a2c18d6f4b92923000974355c2477f59594d2c205a1d25add\n",
        "program=aaac01800:d8b2fe2092e32df94f2ca4109353d9054803f53d8b2b944d4c49648aad42662b\n",
        "launch=aaaa19000:e625388688f771daf8c72dd8db7ed9ed9051f91482ab0dad2d478912f48ac894\n",
        "launch=aaaa10000:dec198662d252e250a8cefcb290369dc9ac4e831dc2e5ebf4b79c906b7af0d40\n",
        "launch=aaaa18080:b342c83d7060c5852f741e8e009d375103df2e1f7c76fbc512e575cd86d7b03d\n",
        "model=3692f52c127d8f4cfc768525f6bb5cba10eebfb20e3e2f75452388b98a3d6243\n",
    );

    const SAMPLE_STATEMENT: &str = r#"{
      "format": "blackthorn-release/1",
      "policy_sha256": "538eff8bc0ee572ee6859d37326a46335cbd06bbc435afdfecee316e24f9f14d",
      "parties": [
        "1b883e5e7630dbdaadf98b3e8af085b361fcdb9536be60766c483650e2fad6e1",
        "3949a1c05ed361a648c28efa0e8d09584e413f25daa4589699a869dffeb7d58e",
        "78f340eb309ceeac89bfadf8ba7395f944b99696c4da65df0fffcf3b110c1c3b"
      ],
      "hosts": ["bt-api.arcium.com"],
      "models": ["3692f52c127d8f4cfc768525f6bb5cba10eebfb20e3e2f75452388b98a3d6243"],
      "model_names": {
        "3692f52c127d8f4cfc768525f6bb5cba10eebfb20e3e2f75452388b98a3d6243": "Qwen4-35B-A3B Abliterated, FP8-Dense + MTP"
      },
      "source_revision": "0ae6bfa",
      "released": "2026-12-12"
    }"#;

    #[test]
    fn matches_live_arcium_policy_sha256_and_verifies_statement() {
        let digest = compute_policy_sha256(SAMPLE_LIVE_POLICY.as_bytes());
        assert_eq!(
            digest,
            "538eff8bc0ee572ee6859d37326a46335cbd06bbc435afdfecee316e24f9f14d"
        );
        let sigstore = r#"{"verificationMaterial":{"tlogEntries":[{"logIndex":"4123639605","integratedTime":"1765500000"}]}}"#;
        let bundle = verify_policy_against_transparency(
            SAMPLE_LIVE_POLICY,
            SAMPLE_STATEMENT,
            Some(sigstore),
            "bt-api.arcium.com",
            None,
            false,
            "2026-12-16T00:00:00Z".into(),
        )
        .unwrap();
        assert!(bundle.verified);
        assert!(!bundle.cpu_tee_in_trust_chain);
        assert_eq!(bundle.policy.pinned_program_writes, 9);
        assert_eq!(bundle.policy.pinned_launch_writes, 3);
        assert_eq!(bundle.mpc_party_count, 3);
        assert!(bundle.mpc_roster_matches_pinned);
        assert_eq!(bundle.rekor_log_index, Some(4123639605));
    }

    #[test]
    fn rejects_tampered_policy_or_wrong_mpc_roster() {
        let tampered = SAMPLE_LIVE_POLICY.replace("0ae6bfa", "bad");
        let _ = tampered;
        let bad_policy = SAMPLE_LIVE_POLICY.replace(
            "3692f52c127d8f4cfc768525f6bb5cba10eebfb20e3e2f75452388b98a3d6243",
            "0000000000000000000000000000000000000000000000000000000000000000",
        );
        let bundle = verify_policy_against_transparency(
            &bad_policy,
            SAMPLE_STATEMENT,
            None,
            "bt-api.arcium.com",
            None,
            false,
            "2026-12-16T00:00:00Z".into(),
        )
        .unwrap();
        assert!(!bundle.verified);
        assert!(!bundle.transparency_logged);

        let wrong_roster = verify_policy_against_transparency(
            SAMPLE_LIVE_POLICY,
            SAMPLE_STATEMENT,
            None,
            "bt-api.arcium.com",
            Some(&["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"]),
            false,
            "2026-12-16T00:00:00Z".into(),
        )
        .unwrap();
        assert!(!wrong_roster.verified);
        assert!(!wrong_roster.mpc_roster_matches_pinned);

        let rekor_check = bundle
            .checks
            .iter()
            .find(|c| c.name == "Sigstore Rekor bundle")
            .unwrap();
        assert!(!rekor_check.ok);
        assert!(!rekor_check.detail.contains("digest matched"));
    }

    #[test]
    fn rejects_invalid_format_duplicates_and_malformed_program_launch_lines() {
        let bad_fmt = SAMPLE_STATEMENT.replace("blackthorn-release/1", "blackthorn-release/99");
        let res = verify_policy_against_transparency(
            SAMPLE_LIVE_POLICY,
            &bad_fmt,
            None,
            "bt-api.arcium.com",
            None,
            false,
            "2026-12-17T00:00:00Z".into(),
        )
        .unwrap();
        assert!(!res.verified);
        assert!(!res.transparency_logged);

        let dup_root = format!("{SAMPLE_LIVE_POLICY}root={}\n", "a".repeat(96));
        assert!(parse_gateway_policy(&dup_root).is_err());

        let dup_model = format!("{SAMPLE_LIVE_POLICY}model={}\n", "b".repeat(64));
        assert!(parse_gateway_policy(&dup_model).is_err());

        let bad_prog = format!("{SAMPLE_LIVE_POLICY}program=missingcolon\n");
        assert!(parse_gateway_policy(&bad_prog).is_err());

        let bad_launch = format!("{SAMPLE_LIVE_POLICY}launch=missingcolon\n");
        assert!(parse_gateway_policy(&bad_launch).is_err());

        let sigstore = r#"{"verificationMaterial":{"tlogEntries":[{"logIndex":"42"}]}}"#;
        let ok_bundle = verify_policy_against_transparency(
            SAMPLE_LIVE_POLICY,
            SAMPLE_STATEMENT,
            Some(sigstore),
            "bt-api.arcium.com",
            None,
            false,
            "2026-12-17T00:00:00Z".into(),
        )
        .unwrap();
        let rekor = ok_bundle
            .checks
            .iter()
            .find(|c| c.name == "Sigstore Rekor bundle")
            .unwrap();
        assert!(
            !rekor.ok,
            "unverified JSON metadata must never claim cryptographic verification"
        );
    }
}
