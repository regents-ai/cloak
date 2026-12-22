//! Modular FFI dispatcher for Arcium Blackthorn (`blackthorn.*` ops).

use std::path::{Path, PathBuf};

use chrono::Utc;
use cloak_core::blackthorn::{
    self, BlackthornConnectionMode, BlackthornMcpDispatchContext, BlackthornReceiptRecord,
    apply_blackthorn_connection_mode, blackthorn_active_spend_summary, blackthorn_bridge_status,
    blackthorn_cli_platform_asset, clear_blackthorn_receipts_preserving_spend,
    detect_blackthorn_cli_in, dispatch_blackthorn_mcp_tool, enforce_blackthorn_network_allowed,
    evaluate_blackthorn_readiness, fetch_and_verify_blackthorn_attestation, install_blackthorn_cli,
    known_blackthorn_models, load_blackthorn_state, mutate_blackthorn_state,
    probe_blackthorn_bridge, probe_blackthorn_direct_cvm, record_blackthorn_bridge_probe,
    record_blackthorn_cvm_probe, record_blackthorn_receipt, run_blackthorn_cli_verify_in,
    start_managed_blackthorn_bridge, stop_managed_blackthorn_bridge, validate_blackthorn_port,
};
use cloak_core::credentials::WalletSigningKey;
use cloak_core::security_profile::SecurityProfile;
use serde_json::{Value, json};

use crate::{FfiError, FfiResult, val};

fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("blackthorn ffi tokio runtime")
    })
}

fn effective_tor(data_dir: &Path, via_tor: bool) -> FfiResult<bool> {
    let persisted = load_blackthorn_state(data_dir).config.via_tor_attestation;
    if persisted && !via_tor {
        return Err(FfiError::new(
            "blackthorn_tor_downgrade_blocked",
            "Tor is enabled for Blackthorn. Direct HTTPS is blocked.",
        ));
    }
    Ok(via_tor || persisted)
}

fn ensure_post_check_posture(
    data_dir: &Path,
    profile: SecurityProfile,
    offline: bool,
    effective_tor: bool,
    clamp_policy: impl Fn(SecurityProfile, bool) -> (SecurityProfile, bool),
) -> FfiResult<()> {
    let (post_profile, post_offline) = clamp_policy(profile, offline);
    let post_tor = load_blackthorn_state(data_dir).config.via_tor_attestation;
    if post_profile != SecurityProfile::PrivateCloud || post_offline || (post_tor && !effective_tor)
    {
        return Err(FfiError::new(
            "blackthorn_posture_changed",
            "Blackthorn check cancelled before saving after posture changed.",
        ));
    }
    Ok(())
}

pub(crate) fn dispatch(
    op: &str,
    params: Value,
    clamp_policy: fn(SecurityProfile, bool) -> (SecurityProfile, bool),
) -> FfiResult {
    match op {
        "blackthorn.status" => {
            let p = ffi_params!(params;
                data_dir: PathBuf,
                security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] has_api_key: bool,
                #[serde(default)] tor_running: bool
            );
            let (profile, offline) = clamp_policy(p.security_profile, p.offline_session_enforced);
            let state = load_blackthorn_state(&p.data_dir);
            let now = Utc::now();
            let spend = blackthorn_active_spend_summary(&state, now);
            let ctx = BlackthornMcpDispatchContext {
                data_dir: &p.data_dir,
                security_profile: profile,
                has_api_key: p.has_api_key,
                is_remote_lease: false,
                offline_session_enforced: offline,
                tor_running: p.tor_running,
            };
            let readiness = evaluate_blackthorn_readiness(&ctx, &state, now);
            let cli = detect_blackthorn_cli_in(Some(&p.data_dir));
            val(json!({
                "state": state,
                "spend": spend,
                "cli": cli,
                "bridge": blackthorn_bridge_status(&p.data_dir, state.config.bridge_port),
                "nativeCliSupported": blackthorn_cli_platform_asset().is_some(),
                "knownModels": known_blackthorn_models(),
                "readiness": readiness,
            }))
        }
        "blackthorn.save_config" => {
            let p = ffi_params!(params;
                data_dir: PathBuf,
                #[serde(default)] connection_mode: Option<BlackthornConnectionMode>,
                #[serde(default)] bridge_port: Option<u16>,
                #[serde(default)] selected_model_id: Option<String>,
                #[serde(default)] via_tor_attestation: Option<bool>,
                #[serde(default)] require_verified_attestation: Option<bool>,
                #[serde(default)] daily_spend_cap_micro_usd: Option<u64>,
                #[serde(default)] per_request_cap_micro_usd: Option<u64>
            );
            let mut stop_bridge = false;
            let next = mutate_blackthorn_state(&p.data_dir, |st| {
                if let Some(mode) = p.connection_mode {
                    stop_bridge |=
                        apply_blackthorn_connection_mode(st, mode, p.selected_model_id.is_some());
                }
                if let Some(port) = p.bridge_port {
                    let port = validate_blackthorn_port(port)?;
                    if st.config.bridge_port != port {
                        stop_bridge = true;
                        st.config.bridge_port = port;
                        st.last_bridge_models.clear();
                        st.last_bridge_checked_at = None;
                    }
                }
                if let Some(model) = p.selected_model_id {
                    let trimmed = model.trim();
                    if !trimmed.is_empty() {
                        st.config.selected_model_id = trimmed.to_string();
                    }
                }
                if let Some(via_tor) = p.via_tor_attestation {
                    st.config.via_tor_attestation = via_tor;
                }
                if let Some(req_att) = p.require_verified_attestation {
                    st.config.require_verified_attestation = req_att;
                }
                if let Some(daily) = p.daily_spend_cap_micro_usd {
                    st.config.daily_spend_cap_micro_usd = daily;
                }
                if let Some(per_req) = p.per_request_cap_micro_usd {
                    st.config.per_request_cap_micro_usd = per_req;
                }
                Ok(())
            })
            .map_err(|e| FfiError::new(e.code(), e.to_string()))?;
            if stop_bridge {
                stop_managed_blackthorn_bridge();
            }
            val(next)
        }
        "blackthorn.probe_cvm_direct" => {
            let p = ffi_params!(params; data_dir: PathBuf, security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool, #[serde(default)] via_tor: bool,
                #[serde(default)] tor_socks_proxy: Option<String>);
            let effective_tor = effective_tor(&p.data_dir, p.via_tor)?;
            let (profile, offline) = clamp_policy(p.security_profile, p.offline_session_enforced);
            let summary = runtime()
                .block_on(probe_blackthorn_direct_cvm(
                    profile,
                    offline,
                    effective_tor,
                    p.tor_socks_proxy.as_deref(),
                ))
                .map_err(|e| FfiError::new(e.code(), e.to_string()))?;
            ensure_post_check_posture(
                &p.data_dir,
                p.security_profile,
                p.offline_session_enforced,
                effective_tor,
                &clamp_policy,
            )?;
            record_blackthorn_cvm_probe(&p.data_dir, summary.clone())
                .map_err(|e| FfiError::new(e.code(), e.to_string()))?;
            val(summary)
        }
        "blackthorn.install_cli" => {
            let p = ffi_params!(params;
                data_dir: PathBuf,
                security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] via_tor: bool,
                #[serde(default)] tor_socks_proxy: Option<String>
            );
            let effective_tor = effective_tor(&p.data_dir, p.via_tor)?;
            let (profile, offline) = clamp_policy(p.security_profile, p.offline_session_enforced);
            let cli = runtime()
                .block_on(install_blackthorn_cli(
                    &p.data_dir,
                    profile,
                    offline,
                    effective_tor,
                    p.tor_socks_proxy.as_deref(),
                ))
                .map_err(|e| FfiError::new(e.code(), e.to_string()))?;
            val(cli)
        }
        "blackthorn.verify_live" => {
            let p = ffi_params!(params;
                data_dir: PathBuf,
                security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] via_tor: bool,
                #[serde(default)] tor_socks_proxy: Option<String>,
                #[serde(default)] include_cli_verify: bool
            );
            let effective_tor = effective_tor(&p.data_dir, p.via_tor)?;
            let (profile, offline) = clamp_policy(p.security_profile, p.offline_session_enforced);
            let mut bundle = runtime()
                .block_on(fetch_and_verify_blackthorn_attestation(
                    profile,
                    offline,
                    effective_tor,
                    p.tor_socks_proxy.as_deref(),
                ))
                .map_err(|e| FfiError::new(e.code(), e.to_string()))?;
            let (mid_profile, mid_offline) =
                clamp_policy(p.security_profile, p.offline_session_enforced);
            let mid_tor = load_blackthorn_state(&p.data_dir)
                .config
                .via_tor_attestation;
            if mid_profile != SecurityProfile::PrivateCloud || mid_offline {
                return Err(FfiError::new(
                    "blackthorn_posture_changed",
                    "Blackthorn check cancelled after security posture changed.",
                ));
            }
            if mid_tor && !effective_tor {
                return Err(FfiError::new(
                    "blackthorn_tor_downgrade_blocked",
                    "Blackthorn Tor routing was enabled during check; discarding direct result.",
                ));
            }
            // Skip invoking external `blackthorn` CLI when Tor is enabled so it
            // can never open a direct clearnet connection bypassing Tor.
            if p.include_cli_verify && !effective_tor && !mid_tor {
                match run_blackthorn_cli_verify_in(Some(&p.data_dir), mid_profile, mid_offline) {
                    Ok(report) => {
                        bundle.cli_checks = report.checks;
                        bundle.cli_gpu_device = report.gpu_device_name;
                        bundle.cli_driver_version = report.driver_version;
                        bundle.cli_vbios_version = report.vbios_version;
                        bundle.verified &= report.verified;
                        if !report.verified {
                            bundle.summary = "Blackthorn GPU verification failed.".into();
                        }
                    }
                    Err(blackthorn::BlackthornError::InvalidConfig(_)) => {}
                    Err(err) => {
                        bundle.verified = false;
                        let detail = cloak_core::redact_and_truncate_line(&err.to_string(), 256);
                        bundle.summary = format!("GPU verification did not finish. {detail}");
                    }
                }
            }
            ensure_post_check_posture(
                &p.data_dir,
                p.security_profile,
                p.offline_session_enforced,
                effective_tor,
                &clamp_policy,
            )?;
            mutate_blackthorn_state(&p.data_dir, |st| {
                st.last_attestation = Some(bundle.clone());
                Ok(())
            })
            .map_err(|e| FfiError::new(e.code(), e.to_string()))?;
            val(bundle)
        }
        "blackthorn.start_bridge" => {
            let p = ffi_params!(params;
                data_dir: PathBuf,
                security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] bridge_port: Option<u16>,
                #[serde(default)] api_key: Option<String>
            );
            let key_opt = p.api_key.map(WalletSigningKey::new).and_then(|key| {
                let trimmed = key.trim();
                (!trimmed.is_empty()).then(|| WalletSigningKey::new(trimmed.to_owned()))
            });
            let port = p
                .bridge_port
                .unwrap_or_else(|| load_blackthorn_state(&p.data_dir).config.bridge_port);
            let check_allowed = || {
                let (profile, offline) =
                    clamp_policy(p.security_profile, p.offline_session_enforced);
                enforce_blackthorn_network_allowed(profile, offline)
            };
            let status = start_managed_blackthorn_bridge(&p.data_dir, port, key_opt, check_allowed)
                .map_err(|e| FfiError::new(e.code(), e.to_string()))?;
            val(status)
        }
        "blackthorn.stop_bridge" => {
            stop_managed_blackthorn_bridge();
            Ok(json!({ "stopped": true }))
        }
        "blackthorn.probe_bridge" => {
            let p = ffi_params!(params;
                data_dir: PathBuf,
                security_profile: SecurityProfile,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] bridge_port: Option<u16>
            );
            let (profile, offline) = clamp_policy(p.security_profile, p.offline_session_enforced);
            let state = load_blackthorn_state(&p.data_dir);
            let port = p.bridge_port.unwrap_or(state.config.bridge_port);
            let probe = runtime()
                .block_on(probe_blackthorn_bridge(profile, offline, port))
                .map_err(|e| FfiError::new(e.code(), e.to_string()))?;
            mutate_blackthorn_state(&p.data_dir, |st| {
                if st.config.bridge_port != state.config.bridge_port {
                    return Err(blackthorn::BlackthornError::InvalidConfig(
                        "Blackthorn bridge port changed during the check.".into(),
                    ));
                }
                st.last_bridge_models.clone_from(&probe.models);
                st.last_bridge_checked_at = Some(probe.checked_at.clone());
                Ok(())
            })
            .map_err(|e| FfiError::new(e.code(), e.to_string()))?;
            record_blackthorn_bridge_probe(
                &p.data_dir,
                port,
                probe.reachable,
                probe.models.clone(),
            );
            val(probe)
        }
        "blackthorn.record_receipt" => {
            let p = ffi_params!(params; data_dir: PathBuf, receipt: BlackthornReceiptRecord);
            let next = record_blackthorn_receipt(&p.data_dir, p.receipt, Utc::now())
                .map_err(|e| FfiError::new(e.code(), e.to_string()))?;
            val(next)
        }
        "blackthorn.clear_receipts" => {
            let p = ffi_params!(params; data_dir: PathBuf);
            let next = clear_blackthorn_receipts_preserving_spend(&p.data_dir)
                .map_err(|e| FfiError::new(e.code(), e.to_string()))?;
            val(next)
        }
        "blackthorn.mcp_tools" => {
            Ok(json!({ "tools": blackthorn::blackthorn_mcp_tool_definitions() }))
        }
        "blackthorn.mcp_dispatch" => {
            let p = ffi_params!(params;
                data_dir: PathBuf,
                name: String,
                #[serde(default)] arguments: Value,
                security_profile: SecurityProfile,
                #[serde(default)] has_api_key: bool,
                #[serde(default)] is_remote_lease: bool,
                #[serde(default)] offline_session_enforced: bool,
                #[serde(default)] tor_running: bool
            );
            let (profile, offline) = clamp_policy(p.security_profile, p.offline_session_enforced);
            let ctx = BlackthornMcpDispatchContext {
                data_dir: &p.data_dir,
                security_profile: profile,
                has_api_key: p.has_api_key,
                is_remote_lease: p.is_remote_lease,
                offline_session_enforced: offline,
                tor_running: p.tor_running,
            };
            let out = dispatch_blackthorn_mcp_tool(&ctx, &p.name, &p.arguments)
                .map_err(|e| FfiError::new(e.code(), e.to_string()))?;
            val(out)
        }
        _ => Err(FfiError::new(
            "unknown_op",
            format!("unsupported blackthorn FFI op: {op}"),
        )),
    }
}
