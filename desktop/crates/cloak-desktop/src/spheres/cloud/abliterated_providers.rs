//! Lutheos (`https://lutheos.com/v1`) and Morph (`https://api.morphllm.com/v1`)
//! live probes and provider detail panels (serving both Normal and Abliterated models).

use crate::spheres::shared_integration::{send_bounded_http, tor_http_client};
use crate::workspace::WorkspaceWindow;
use cloak_ui_kit::{Format, Row, UiSurface};
use gpui_kit::*;

const LUTHEOS_API_BASE: &str = "https://lutheos.com/v1";
const LUTHEOS_PUBLIC_MODELS_URL: &str = "https://lutheos.com/api/models.json";
const MORPH_API_BASE: &str = "https://api.morphllm.com/v1";
const MORPH_PUBLIC_MODELS_URL: &str = "https://www.morphllm.com/api/models/json";
const MAX_PROVIDER_PROBE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CatalogProbeTarget {
    Lutheos,
    Morph,
}

pub(super) async fn probe_catalog_provider(
    target: CatalogProbeTarget,
    via_tor: bool,
    tor_proxy: Option<String>,
    api_key: Option<&str>,
    via: &str,
) -> Result<(String, Option<String>), (String, Option<String>)> {
    let (name, base, public_url, auth_err, key_hint, models_lbl, cat_lbl) = match target {
        CatalogProbeTarget::Lutheos => (
            "Lutheos",
            LUTHEOS_API_BASE,
            LUTHEOS_PUBLIC_MODELS_URL,
            "Lutheos rejected your API key (HTTP 401). Check your lrsk-... key at lutheos.com.",
            "Add your lrsk-... API key from lutheos.com/sign-in to chat.",
            "Lutheos models",
            "Lutheos public catalog",
        ),
        CatalogProbeTarget::Morph => (
            "Morph",
            MORPH_API_BASE,
            MORPH_PUBLIC_MODELS_URL,
            "Morph rejected your API key (HTTP 401). Check your key at morphllm.com/dashboard.",
            "Add your Morph API key from morphllm.com/dashboard/api-keys to chat.",
            "Morph models",
            "Morph public catalog",
        ),
    };
    let (_tor_resolver, client) = tor_http_client!(
        via_tor,
        tor_proxy,
        "Tor routing is required, but no live managed Tor proxy is available."
    )
    .map_err(|e| (format!("{name} HTTP client unavailable"), Some(e)))?;

    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        let models_url = format!("{base}/models");
        let req = client
            .get(&models_url)
            .header("Accept", "application/json")
            .header("Authorization", format!("Bearer {key}"));
        let (code, bytes) = send_bounded_http!(req, MAX_PROVIDER_PROBE_BYTES, models_lbl)
            .map_err(|e| (format!("{name} endpoint unreachable"), Some(e)))?;
        if code == 401 {
            return Err((auth_err.to_owned(), Some(models_url)));
        }
        if !(200..300).contains(&code) {
            return Err((format!("{name} returned HTTP {code}"), Some(models_url)));
        }
        let count = count_data_array(&bytes).map_or_else(
            || format!("HTTP {code}"),
            |n| Format::plural(n, "model", "models"),
        );
        return Ok((
            format!("{name} accepted your key · {count} ({via})"),
            Some(models_url),
        ));
    }

    let req = client.get(public_url).header("Accept", "application/json");
    let (code, bytes) = send_bounded_http!(req, MAX_PROVIDER_PROBE_BYTES, cat_lbl)
        .map_err(|e| (format!("{name} catalog unreachable"), Some(e)))?;
    if !(200..300).contains(&code) {
        return Err((
            format!("{name} catalog returned HTTP {code}"),
            Some(public_url.to_owned()),
        ));
    }
    let summary = match target {
        CatalogProbeTarget::Lutheos => summarize_lutheos_catalog(&bytes),
        CatalogProbeTarget::Morph => {
            count_data_array(&bytes).map(|n| format!("{n} catalog entries"))
        }
    }
    .unwrap_or_else(|| format!("HTTP {code}"));
    Ok((
        format!("{name} catalog reachable · {summary} ({via})"),
        Some(format!("{public_url} · {key_hint}")),
    ))
}

fn count_data_array(bytes: &[u8]) -> Option<usize> {
    serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|v| {
            v.get("data")
                .and_then(serde_json::Value::as_array)
                .map(Vec::len)
        })
}

fn summarize_lutheos_catalog(bytes: &[u8]) -> Option<String> {
    let val = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
    let arr = val.get("data")?.as_array()?;
    let abliterated = arr
        .iter()
        .filter(|m| m.get("kind").and_then(serde_json::Value::as_str) == Some("abliterated"))
        .count();
    let standard = arr.len().saturating_sub(abliterated);
    Some(format!("{abliterated} abliterated · {standard} normal"))
}

impl WorkspaceWindow {
    pub(super) fn render_lutheos_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = [
            Row::kv_sub(
                "Normal & Abliterated Models (Contract ZDR)",
                "Serves weight-abliterated models (DeepSeek V4.1 Flash 1214, Qwen4 35B BF16, \
                 GLM 5.3, Kimi K3.1 Pro) alongside standard twins on the same lrsk-... key. \
                 GPU partners retain neither prompts nor replies after completion.",
                "Normal · Abliterated",
                cx,
            ),
            Row::kv_sub(
                "Prepaid Crypto & Plan Billing",
                "Top up prepaid USD balances from $1 across 146 coins (no card required) or use \
                 non-renewing 30-day plans at lutheos.com. Failed requests before output starts \
                 are not billed.",
                "Prepaid USD",
                cx,
            ),
        ];
        UiSurface::group_rows("lutheos-panel", rows, cx).into_any_element()
    }

    pub(super) fn render_morph_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = [
            Row::kv_sub(
                "Normal & Privileged Abliterated Models",
                "Serves fast open-weight models (DeepSeek V4.1 Flash 1214, Kimi K3.1 Pro, \
                 GLM-5.3, Qwen4 35B, Amazon Ergo) with automatic prefix caching. Uncensored / \
                 abliterated models (morph-*-abliterated) require organization approval at \
                 morphllm.com/privileged-access (HTTP 403 until approved).",
                "Normal · Abliterated",
                cx,
            ),
            Row::kv_sub(
                "Retention & Billing Posture",
                "Standard pay-as-you-go keys use Morph cloud inference with volatile LRU prefix \
                 caching; ZDR keys are an Enterprise option. Prepaid USD credits, Ultra $200/mo, \
                 or Base USDC credit top-ups are managed at morphllm.com/dashboard.",
                "Pay-as-you-go / Ultra",
                cx,
            ),
        ];
        UiSurface::group_rows("morph-panel", rows, cx).into_any_element()
    }
}
