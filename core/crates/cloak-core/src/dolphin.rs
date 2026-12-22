//! Dolphin Network (`dphn.ai`) shared endpoint constants and bounded public metrics parsers.

use serde_json::Value;

pub const DOLPHIN_API_BASE: &str = "https://lighthouse.dphn.ai/run/text-v/v1";
pub const DOLPHIN_METRICS_MODELS_URL: &str = "https://api.dphn.ai/metrics/network/models";
pub const DOLPHIN_METRICS_STATS_URL: &str = "https://api.dphn.ai/metrics/network/stats";
pub const DOLPHIN_DEFAULT_MODEL: &str = "deepseek-ai/DeepSeek-V4.1-Flash";

/// Live pricing entry returned by `GET https://api.dphn.ai/metrics/network/models`.
#[derive(Debug, Clone, PartialEq)]
pub struct DolphinModelMetric {
    pub id: String,
    pub context_length: u64,
    pub input_price: Option<f64>,
    pub cached_input_price: Option<f64>,
    pub output_price: Option<f64>,
}

/// Live fleet snapshot returned by `GET https://api.dphn.ai/metrics/network/stats`.
#[derive(Debug, Clone, PartialEq)]
pub struct DolphinPoolStats {
    pub workers: u64,
    pub gpus: u64,
    pub slots: u64,
    pub in_use_slots: u64,
    pub tokens_per_second_5m: Option<f64>,
    pub live_models: Vec<String>,
}

fn finite_nonneg(val: Option<&Value>) -> Option<f64> {
    val.and_then(Value::as_f64)
        .filter(|n| n.is_finite() && *n >= 0.0)
}

pub fn parse_dolphin_models_metrics(bytes: &[u8]) -> Result<Vec<DolphinModelMetric>, String> {
    let root: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid Dolphin models JSON: {e}"))?;
    let arr = root
        .as_array()
        .or_else(|| root.get("data").and_then(Value::as_array))
        .ok_or_else(|| "Dolphin models metrics did not return an array.".to_string())?;
    let mut out = Vec::new();
    for item in arr.iter().take(128) {
        let Some(id) = item
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        out.push(DolphinModelMetric {
            id: id.to_owned(),
            context_length: item
                .get("context_length")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            input_price: finite_nonneg(item.get("input_price")),
            cached_input_price: finite_nonneg(item.get("cached_input_price")),
            output_price: finite_nonneg(item.get("output_price")),
        });
    }
    Ok(out)
}

pub fn parse_dolphin_pool_stats(bytes: &[u8]) -> Result<DolphinPoolStats, String> {
    let root: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid Dolphin stats JSON: {e}"))?;
    let live = root
        .get("live")
        .and_then(Value::as_object)
        .ok_or_else(|| "Dolphin stats payload omitted live pool metrics.".to_string())?;
    let live_models = live
        .get("models")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    m.get("model")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                })
                .take(32)
                .collect()
        })
        .unwrap_or_default();
    Ok(DolphinPoolStats {
        workers: live.get("workers").and_then(Value::as_u64).unwrap_or(0),
        gpus: live.get("gpus").and_then(Value::as_u64).unwrap_or(0),
        slots: live.get("slots").and_then(Value::as_u64).unwrap_or(0),
        in_use_slots: live
            .get("in_use_slots")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        tokens_per_second_5m: finite_nonneg(root.pointer("/throughput/tokens_per_second_5m")),
        live_models,
    })
}

pub fn format_dolphin_pool_detail(
    models: &[DolphinModelMetric],
    stats: Option<&DolphinPoolStats>,
) -> String {
    let mut parts = Vec::new();
    if let Some(st) = stats {
        let mut fleet = format!(
            "{} workers · {} GPUs · {}/{} slots",
            st.workers, st.gpus, st.in_use_slots, st.slots
        );
        if let Some(tps) = st.tokens_per_second_5m {
            if tps >= 1_000_000.0 {
                fleet.push_str(&format!(" · {:.2}M tok/s", tps / 1_000_000.0));
            } else if tps >= 1_000.0 {
                fleet.push_str(&format!(" · {:.1}k tok/s", tps / 1_000.0));
            } else {
                fleet.push_str(&format!(" · {:.0} tok/s", tps));
            }
        }
        parts.push(fleet);
    }
    if let Some(first) = models.first() {
        let price = match (first.input_price, first.output_price) {
            (Some(i), Some(o)) => format!(" (${i:.2}/${o:.2} per 1M)"),
            _ => String::new(),
        };
        parts.push(format!("{}{price}", first.id));
    }
    parts.join(" · ")
}
