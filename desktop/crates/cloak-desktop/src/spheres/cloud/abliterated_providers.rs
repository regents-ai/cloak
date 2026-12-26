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

pub(super) async fn probe_lutheos_live(
    via_tor: bool,
    tor_proxy: Option<String>,
    api_key: Option<&str>,
    via: &str,
) -> Result<(String, Option<String>), (String, Option<String>)> {
    let (_tor_resolver, client) = tor_http_client!(
        via_tor,
        tor_proxy,
        "Tor routing is required, but no live managed Tor proxy is available."
    )
    .map_err(|e| ("Lutheos HTTP client unavailable".to_owned(), Some(e)))?;

    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        let models_url = format!("{LUTHEOS_API_BASE}/models");
        let req = client
            .get(&models_url)
            .header("Accept", "application/json")
            .header("Authorization", format!("Bearer {key}"));
        let (code, bytes) = send_bounded_http!(req, MAX_PROVIDER_PROBE_BYTES, "Lutheos models")
            .map_err(|e| ("Lutheos endpoint unreachable".to_owned(), Some(e)))?;
        if code == 401 {
            return Err((
                "Lutheos rejected your API key (HTTP 401). Check your lrsk-... key at lutheos.com."
                    .to_owned(),
                Some(models_url),
            ));
        }
        if !(200..300).contains(&code) {
            return Err((format!("Lutheos returned HTTP {code}"), Some(models_url)));
        }
        let count = count_data_array(&bytes).map_or_else(
            || format!("HTTP {code}"),
            |n| Format::plural(n, "model", "models"),
        );
        return Ok((
            format!("Lutheos accepted your key · {count} ({via})"),
            Some(models_url),
        ));
    }

    let req = client
        .get(LUTHEOS_PUBLIC_MODELS_URL)
        .header("Accept", "application/json");
    let (code, bytes) = send_bounded_http!(req, MAX_PROVIDER_PROBE_BYTES, "Lutheos public catalog")
        .map_err(|e| ("Lutheos catalog unreachable".to_owned(), Some(e)))?;
    if !(200..300).contains(&code) {
        return Err((
            format!("Lutheos catalog returned HTTP {code}"),
            Some(LUTHEOS_PUBLIC_MODELS_URL.to_owned()),
        ));
    }
    let summary = summarize_lutheos_catalog(&bytes).unwrap_or_else(|| format!("HTTP {code}"));
    Ok((
        format!("Lutheos catalog reachable · {summary} ({via})"),
        Some(format!(
            "{LUTHEOS_PUBLIC_MODELS_URL} · Add your lrsk-... API key from lutheos.com/sign-in to chat."
        )),
    ))
}

pub(super) async fn probe_morph_live(
    via_tor: bool,
    tor_proxy: Option<String>,
    api_key: Option<&str>,
    via: &str,
) -> Result<(String, Option<String>), (String, Option<String>)> {
    let (_tor_resolver, client) = tor_http_client!(
        via_tor,
        tor_proxy,
        "Tor routing is required, but no live managed Tor proxy is available."
    )
    .map_err(|e| ("Morph HTTP client unavailable".to_owned(), Some(e)))?;

    if let Some(key) = api_key.map(str::trim).filter(|k| !k.is_empty()) {
        let models_url = format!("{MORPH_API_BASE}/models");
        let req = client
            .get(&models_url)
            .header("Accept", "application/json")
            .header("Authorization", format!("Bearer {key}"));
        let (code, bytes) = send_bounded_http!(req, MAX_PROVIDER_PROBE_BYTES, "Morph models")
            .map_err(|e| ("Morph endpoint unreachable".to_owned(), Some(e)))?;
        if code == 401 {
            return Err((
                "Morph rejected your API key (HTTP 401). Check your key at morphllm.com/dashboard."
                    .to_owned(),
                Some(models_url),
            ));
        }
        if !(200..300).contains(&code) {
            return Err((format!("Morph returned HTTP {code}"), Some(models_url)));
        }
        let count = count_data_array(&bytes).map_or_else(
            || format!("HTTP {code}"),
            |n| Format::plural(n, "model", "models"),
        );
        return Ok((
            format!("Morph accepted your key · {count} ({via})"),
            Some(models_url),
        ));
    }

    let req = client
        .get(MORPH_PUBLIC_MODELS_URL)
        .header("Accept", "application/json");
    let (code, bytes) = send_bounded_http!(req, MAX_PROVIDER_PROBE_BYTES, "Morph public catalog")
        .map_err(|e| ("Morph catalog unreachable".to_owned(), Some(e)))?;
    if !(200..300).contains(&code) {
        return Err((
            format!("Morph catalog returned HTTP {code}"),
            Some(MORPH_PUBLIC_MODELS_URL.to_owned()),
        ));
    }
    let count = count_data_array(&bytes).map_or_else(
        || format!("HTTP {code}"),
        |n| format!("{n} catalog entries"),
    );
    Ok((
        format!("Morph catalog reachable · {count} ({via})"),
        Some(format!(
            "{MORPH_PUBLIC_MODELS_URL} · Add your Morph API key from morphllm.com/dashboard/api-keys to chat."
        )),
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
