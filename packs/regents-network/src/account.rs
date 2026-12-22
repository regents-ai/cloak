//! Regents Account (OAuth PKCE + Techtree orders), SIWA agent ops, and directory lookup engine.

use std::path::Path;

use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::regents_account::{
    DeviceLinkPollStatus, PendingDeviceLink, RegentsAccountManager, RegentsTechtreeDownloadResult,
};
use cloak_core::regents_work::{self, AgentRequest};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{SecretStore, read_bounded_regular_file_if_present, reject_symlink_path};
use serde_json::{Value, json};

use crate::directory::{
    PkceDeviceLinkState, RegentsResultItem, RegentsSlug, TechtreeOrderItem, connected_account,
    format_account_label, map_reply_to_items, map_techtree_order,
};

pub const MAX_ACCOUNT_STATE_BYTES: u64 = 4 * 1024 * 1024;

fn redacted<E: std::fmt::Display>(err: E) -> String {
    redact_diagnostic_text(&err.to_string())
}

pub fn account_manager(dir: &Path) -> Result<RegentsAccountManager, String> {
    RegentsAccountManager::new(dir, SecretStore::new(dir)).map_err(redacted)
}

/// Strictly read-only account hydration (never writes or mutates disk state).
pub fn load_readonly_account(dir: &Path, prof: SecurityProfile) -> PkceDeviceLinkState {
    let sealed = dir.join("regents-account.sealed");
    let present =
        read_bounded_regular_file_if_present(&sealed, MAX_ACCOUNT_STATE_BYTES, "regents-account")
            .is_ok_and(|v| v.is_some());
    if !present {
        return PkceDeviceLinkState::Disconnected;
    }
    let Some(st) = account_manager(dir)
        .ok()
        .and_then(|m| m.status(prof).ok())
        .filter(|s| s.connected)
    else {
        return PkceDeviceLinkState::Disconnected;
    };
    let Some(acct) = st.account else {
        return PkceDeviceLinkState::Disconnected;
    };
    connected_account(
        st.device_id.unwrap_or_else(|| "desktop".into()),
        &acct,
        format_account_label(&acct),
        st.session_expires_at_unix.unwrap_or(0),
    )
}

pub async fn start_device_link(
    dir: &Path,
    platform_os: &str,
    app_version: &str,
) -> Result<PendingDeviceLink, String> {
    let lbl = format!("Cloak Desktop ({platform_os})");
    account_manager(dir)?
        .start_device_link(
            SecurityProfile::PrivateCloud,
            &lbl,
            platform_os,
            app_version,
        )
        .await
        .map_err(redacted)
}

pub async fn poll_device_link(
    mgr: &RegentsAccountManager,
    pending: &PendingDeviceLink,
) -> Result<(DeviceLinkPollStatus, Option<i64>), String> {
    let st = mgr
        .poll_device_link(SecurityProfile::PrivateCloud, pending)
        .await
        .map_err(redacted)?;
    let exp = matches!(st, DeviceLinkPollStatus::Approved { .. })
        .then(|| {
            mgr.status(SecurityProfile::PrivateCloud)
                .ok()
                .and_then(|s| s.session_expires_at_unix)
        })
        .flatten();
    Ok((st, exp))
}

pub async fn disconnect_account(dir: &Path, prof: SecurityProfile) -> Result<bool, String> {
    account_manager(dir)?
        .disconnect(prof)
        .await
        .map_err(redacted)
}

pub async fn fetch_techtree_orders(dir: &Path) -> Result<Vec<TechtreeOrderItem>, String> {
    let raw = account_manager(dir)?
        .fetch_techtree_orders(SecurityProfile::PrivateCloud)
        .await
        .map_err(redacted)?;
    Ok(raw.into_iter().map(map_techtree_order).collect())
}

pub async fn download_techtree_order_package(
    dir: &Path,
    order_id: &str,
    expected_sha256: Option<&str>,
    filename: Option<&str>,
) -> Result<RegentsTechtreeDownloadResult, String> {
    let dest = dir.join("techtree-downloads");
    reject_symlink_path(&dest)
        .map_err(|e| format!("Refusing symlinked download folder: {}", redacted(e)))?;
    account_manager(dir)?
        .download_techtree_order_package(
            SecurityProfile::PrivateCloud,
            order_id,
            expected_sha256,
            filename,
            &dest,
        )
        .await
        .map_err(redacted)
}

pub async fn run_siwa_agent(
    prof: SecurityProfile,
    offline: bool,
    via_tor: bool,
    proxy: Option<&str>,
    req: AgentRequest,
    dir: &Path,
) -> Result<Option<String>, String> {
    let is_status = matches!(req, AgentRequest::Status { .. });
    let rep = regents_work::agent(prof, offline, via_tor, proxy, req, dir).await?;
    if !is_status {
        return Ok(None);
    }
    let v = serde_json::to_value(&rep).map_err(|e| e.to_string())?;
    let f = |k| v.pointer(k).and_then(Value::as_str);
    let t = f("/items/0/title").unwrap_or("SIWA identity");
    let k = f("/items/0/kind").unwrap_or("Checked");
    Ok(Some(format!(
        "{t}: {k} (RFC 9421 verified against regents.sh)."
    )))
}

pub struct RegentsLookupParams<'a> {
    pub profile: SecurityProfile,
    pub offline: bool,
    pub via_tor: bool,
    pub proxy: Option<&'a str>,
    pub slug: RegentsSlug,
    pub op_wire: &'a str,
    pub input: &'a str,
    pub req_id: &'a str,
    pub lane: &'a str,
}

pub async fn run_regents_lookup(
    params: RegentsLookupParams<'_>,
    dir: &Path,
) -> Result<(Vec<RegentsResultItem>, String), String> {
    let val = json!({
        "op": params.op_wire,
        "input": params.input,
        "requestId": params.req_id,
    });
    let req: regents_work::Request =
        serde_json::from_value(val).map_err(|_| "Could not encode Regents lookup request.")?;
    let reply = regents_work::run(
        params.profile,
        params.offline,
        params.via_tor,
        params.proxy,
        req,
        dir,
    )
    .await?;
    map_reply_to_items(params.slug, params.op_wire, params.lane, &reply)
}
