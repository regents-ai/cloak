//! Fireworks AI (`api.fireworks.ai` / `us.api.fireworks.ai`) detail panel and live probe.

use super::detail::reset_cloud_transport;
use super::schema::CloudProviderKey;
use super::state::{CloudSphereGlobal, CloudUiState};
use crate::spheres::shared_integration::{send_bounded_http, tor_http_client};
use crate::workspace::WorkspaceWindow;
use cloak_core::{FireworksResidency, is_fireworks_first_party_model};
use cloak_ui_kit::{Format, Row, SectionTabs, UiSurface};
use gpui_kit::*;

const MAX_FIREWORKS_PROBE_BYTES: usize = 2 * 1024 * 1024;

pub(super) async fn probe_fireworks_live(
    via_tor: bool,
    tor_proxy: Option<String>,
    base_url: &str,
    api_key: Option<&str>,
    via: &str,
) -> Result<(String, Option<String>), (String, Option<String>)> {
    let (_tor_resolver, client) = tor_http_client!(
        via_tor,
        tor_proxy,
        "Tor routing is required, but no live managed Tor proxy is available."
    )
    .map_err(|e| ("Fireworks HTTP client unavailable".to_owned(), Some(e)))?;
    let models_url = format!("{}/models", base_url.trim_end_matches('/'));
    let key = api_key.map(str::trim).filter(|k| !k.is_empty());
    let mut req = client.get(&models_url).header("Accept", "application/json");
    if let Some(key) = key {
        req = req.header("Authorization", format!("Bearer {key}"));
    }
    let (code, bytes) = send_bounded_http!(req, MAX_FIREWORKS_PROBE_BYTES, "Fireworks models")
        .map_err(|e| ("Fireworks endpoint unreachable".to_owned(), Some(e)))?;
    if key.is_none() && code == 401 {
        return Ok((
            format!("Fireworks endpoint reachable ({via})"),
            Some(format!(
                "{models_url} · Add your Fireworks API key (fw_...) from app.fireworks.ai \
                 to list models."
            )),
        ));
    }
    if code == 403 {
        let text = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
        let hint = if text.contains("region")
            || text.contains("location")
            || text.contains("us.api.fireworks.ai")
        {
            "Blocked by account Inference Location policy — switch Residency to US-only \
             (us.api.fireworks.ai)."
        } else {
            "HTTP 403 Forbidden — check your Fireworks API key and Governance settings at \
             app.fireworks.ai."
        };
        return Err((hint.to_owned(), Some(models_url)));
    }
    if !(200..300).contains(&code) {
        return Err((format!("Fireworks returned HTTP {code}"), Some(models_url)));
    }
    let z_count = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|v| {
            v.get("data")
                .and_then(serde_json::Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter(|m| {
                            m.get("id")
                                .and_then(serde_json::Value::as_str)
                                .is_some_and(is_fireworks_first_party_model)
                        })
                        .count()
                })
        });
    let Some(n) = z_count else {
        return Err((
            "Fireworks returned an unreadable model list.".into(),
            Some(models_url),
        ));
    };
    let count = Format::plural(n, "serverless model", "serverless models");
    let detail = if key.is_some() {
        models_url
    } else {
        "Add a Fireworks API key to chat.".into()
    };
    Ok((
        format!("Fireworks reachable · {count} ({via})"),
        Some(detail),
    ))
}

impl WorkspaceWindow {
    pub(super) fn render_fireworks_panel(
        &self,
        ui: &CloudUiState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (wid, weak, svc) = (
            self.window_id.clone(),
            cx.weak_entity(),
            self.service.clone(),
        );
        let residency_row = Row::sub(
            "Serverless residency",
            "Global (api.fireworks.ai) or US-only (us.api.fireworks.ai, 1.25x–1.5x serverless \
             pricing; pins to US routers with no global fallback).",
            SectionTabs::choices(
                "fireworks-residency",
                &[
                    (FireworksResidency::Global, "Global"),
                    (FireworksResidency::UsOnly, "US-only"),
                ],
                ui.fireworks_residency,
                move |res, _, cx| {
                    let Some(live) = weak.upgrade().and_then(|v| v.read(cx).live_cloud_stamp(cx))
                    else {
                        return;
                    };
                    let current = cx
                        .default_global::<CloudSphereGlobal>()
                        .entry_mut(&wid)
                        .fireworks_residency;
                    if current == res {
                        return;
                    }
                    if let Err(err) = svc.set_fireworks_residency(res) {
                        cx.default_global::<CloudSphereGlobal>()
                            .entry_mut(&wid)
                            .set_notice(err, live);
                        let _ = weak.update(cx, |_, cx| cx.notify());
                        return;
                    }
                    let st = cx.default_global::<CloudSphereGlobal>().entry_mut(&wid);
                    reset_cloud_transport(st);
                    st.fireworks_residency = res;
                    st.provider_health.remove(&CloudProviderKey::Fireworks);
                    let _ = weak.update(cx, |_, cx| cx.notify());
                },
            ),
            cx,
        );
        let info_row = Row::kv_sub(
            "Audited Serverless ZDR (Trail of Bits)",
            "Default ZDR on Fireworks serverless inference (assessed against 7 ZDR commitments). \
             Third-party Nexus models and store: true are blocked. Account-isolated RAM prompt \
             cache clears within 24h. Manage keys & Governance at app.fireworks.ai.",
            "Prepaid USD",
            cx,
        );
        UiSurface::group_rows("fireworks-panel", [residency_row, info_row], cx).into_any_element()
    }
}
