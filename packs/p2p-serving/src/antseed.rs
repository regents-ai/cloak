//! Non-UI Antseed cockpit & Malibu socket runtime: strict loopback buyer HTTP probing,
//! verifier conflict classification, activity heatmap projection, and verified owner Unix socket.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::colony::ColonyRuntimeSnapshot;
use cloak_core::antseed_mcp::{
    AntseedCliDetection, AntseedColonyLedgerFile, AntseedColonySessionRecord,
    AntseedOperationalHealthSnapshot, AntseedVerifierStatus, WorkActivityHeatmapSnapshot,
    WorkHeatmapDay, dispatch_antseed_mcp_tool, parse_verifier_mismatch_error,
    resolve_antseed_cli_and_node, write_antseed_runtime_health,
};
use cloak_core::app_platform::DomainMcpCallContext;
use cloak_core::storage::{read_bounded_regular_file_if_present, spawn_managed_child};
use cloak_pack_sdk::json_util::{vb, vs, vu};
use cloak_pack_sdk::path_safety::{format_thousands, format_usd_micros, plural};
use serde_json::{Value, json};

pub const ANTSEED_LOOPBACK_V1: &str = "http://127.0.0.1:8377/v1";
pub const OVERVIEW_HEATMAP_DAYS: usize = 28;

/// Distinct buyer probe states keeping verifier conflicts and seller rejections separate
/// from an offline local buyer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AntseedBuyerProbeOutcome {
    Ready {
        model_count: usize,
        model_ids: Vec<String>,
    },
    VerifierMismatch {
        pinned: Option<String>,
        installed: Option<String>,
        detail: String,
    },
    VerificationFailed {
        detail: String,
    },
    Offline {
        reason: String,
    },
}

pub fn classify_antseed_buyer_http_error(status: u16, body: &[u8]) -> AntseedBuyerProbeOutcome {
    let b = &body[..body.len().min(4096)];
    let detail = serde_json::from_slice::<Value>(b)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| String::from_utf8_lossy(b).into_owned());
    let clean = detail.trim();
    if matches!(status, 500 | 502 | 503) {
        if let Some((pinned, installed)) = parse_verifier_mismatch_error(clean) {
            let detail = match &installed {
                Some(i) => format!(
                    "Verifier version conflict: {i} installed, {pinned} required by @antseed/cli."
                ),
                None => format!(
                    "Pinned verifier @antseed/antseed-verifier@{pinned} is not prepared yet."
                ),
            };
            return AntseedBuyerProbeOutcome::VerifierMismatch {
                pinned: Some(pinned),
                installed,
                detail,
            };
        }
        if clean.contains("@antseed/antseed-verifier") && clean.contains("version-locked") {
            return AntseedBuyerProbeOutcome::VerifierMismatch {
                pinned: None,
                installed: None,
                detail: "Antseed’s pinned verifier version changed. Prepare it and restart buyer."
                    .into(),
            };
        }
        if clean.contains("failed required verification") {
            return AntseedBuyerProbeOutcome::VerificationFailed {
                detail: "Antseed couldn’t verify the selected seller.".into(),
            };
        }
    }
    AntseedBuyerProbeOutcome::Offline {
        reason: "Buyer unreachable. Start the local buyer and try again.".into(),
    }
}

pub async fn probe_antseed_buyer_http() -> AntseedBuyerProbeOutcome {
    let off = |r: &str| AntseedBuyerProbeOutcome::Offline { reason: r.into() };
    let unreach = || off("Buyer unreachable. Start the local buyer and try again.");
    let Ok(cli) = cloak_core::build_strict_loopback_client(
        Some(Duration::from_secs(2)),
        Duration::from_secs(5),
    ) else {
        return unreach();
    };
    let Ok(mut resp) = cli
        .get(format!("{ANTSEED_LOOPBACK_V1}/models"))
        .send()
        .await
    else {
        return unreach();
    };
    let (st, ok) = (resp.status().as_u16(), resp.status().is_success());
    let lim = if ok { 2 * 1024 * 1024 } else { 4096 };
    if resp.content_length().is_some_and(|n| n > lim as u64) {
        return unreach();
    }
    let mut bytes = Vec::new();
    while let Ok(Some(ch)) = resp.chunk().await {
        if bytes.len().saturating_add(ch.len()) > lim {
            break;
        }
        bytes.extend_from_slice(&ch);
    }
    if !ok {
        return classify_antseed_buyer_http_error(st, &bytes);
    }
    let Ok(body) = serde_json::from_slice::<Value>(&bytes) else {
        return off("Unreadable response from local buyer. Check status and retry.");
    };
    if let Some(m) = body
        .pointer("/error/message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        && m.contains("@antseed/antseed-verifier")
        && m.contains("version-locked")
    {
        return classify_antseed_buyer_http_error(502, &bytes);
    }
    let Some(ms) = [&body["data"], &body["models"], &body]
        .into_iter()
        .find_map(Value::as_array)
    else {
        return off("No buyer model list. Check the buyer and retry.");
    };
    let model_ids = ms
        .iter()
        .take(6)
        .filter_map(|m| {
            m.get("id")
                .or_else(|| m.get("model"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    AntseedBuyerProbeOutcome::Ready {
        model_count: ms.len(),
        model_ids,
    }
}

pub fn verifier_cockpit_summary(
    v: Option<&AntseedVerifierStatus>,
    req: bool,
) -> (&'static str, String) {
    let pin = v
        .and_then(|x| x.pinned_version.as_deref())
        .unwrap_or("pinned");
    match v.map(|x| x.status.as_str()) {
        Some("aligned") => ("Prepared", format!("Pinned verifier v{pin} installed")),
        Some("drifted") => (
            "Drift",
            format!(
                "{} installed · {} pinned",
                v.and_then(|x| x.installed_version.as_deref())
                    .unwrap_or("?"),
                v.and_then(|x| x.pinned_version.as_deref()).unwrap_or("?")
            ),
        ),
        Some("missing") if req => ("Required", format!("Prepare v{pin} before starting")),
        Some("missing") => ("Not installed", format!("v{pin} available on demand")),
        Some("unsafe_path") => (
            "Unsafe path",
            "Remove symlinks in ~/.antseed/plugins".into(),
        ),
        _ => (
            "Standby",
            "Built-in Colony needs no CLI; verifier checks buyer peers".into(),
        ),
    }
}

pub fn antseed_activity(h: &AntseedOperationalHealthSnapshot) -> (bool, bool, bool) {
    let on = |v: &str| matches!(v, "on" | "outside" | "running" | "starting");
    let colony_active = matches!(
        h.colony_phase.as_str(),
        "sharing" | "starting" | "connecting" | "waiting" | "retrying"
    );
    let colony = h.external_colony_running || colony_active;
    (on(&h.buyer_state), on(&h.seller_state), colony)
}

pub fn serving_posture_summary_from_health(
    h: &AntseedOperationalHealthSnapshot,
    net: bool,
    locked: bool,
) -> (&'static str, String) {
    if locked {
        return ("Locked", "Unlock Cloak to inspect live serving".into());
    }
    if !net {
        return ("Paused", "Blocked by Settings privacy posture".into());
    }
    let fail = h.buyer_state == "failed"
        || h.seller_state == "failed"
        || matches!(h.colony_phase.as_str(), "failed" | "stop_unconfirmed");
    let (buyer, seller, colony) = antseed_activity(h);
    let state = match (colony, buyer, seller) {
        (true, true, _) => "Serving + Buyer",
        (true, false, true) => "Serving + Seller",
        (true, false, false) => "Serving (E2EE)",
        (false, true, true) => "Buyer + Seller",
        (false, true, false) => "Buyer Active",
        (false, false, true) => "Seller Active",
        (false, false, false) if h.colony_phase == "stopping" => "Stopping",
        (false, false, false) if h.colony_phase == "paused" => "Paused",
        (false, false, false) if fail => "Faulted",
        (false, false, false) if h.colony_plan_ready && h.local_model_count > 0 => "Prepared",
        (false, false, false) => "Stopped",
    };
    (
        state,
        format!(
            "Colony: {} · Buyer: {} · Seller: {}",
            h.colony_phase, h.buyer_state, h.seller_state
        ),
    )
}

pub fn heatmap_from_counts(pat: [u32; OVERVIEW_HEATMAP_DAYS]) -> WorkActivityHeatmapSnapshot {
    let today = chrono::Utc::now().date_naive();
    let max_d = pat.iter().copied().max().unwrap_or(0);
    let mut snap = WorkActivityHeatmapSnapshot {
        days: Vec::with_capacity(OVERVIEW_HEATMAP_DAYS),
        max_day_events: max_d,
        ..Default::default()
    };
    for (i, total) in pat.into_iter().enumerate() {
        let date_utc = (today - chrono::Duration::days((OVERVIEW_HEATMAP_DAYS - 1 - i) as i64))
            .format("%Y-%m-%d")
            .to_string();
        let (antseed_colony, other_work) = ((total * 3) / 4, total - (total * 3) / 4);
        let level = if total == 0 {
            0
        } else if max_d <= 1 {
            4
        } else {
            1 + (((total - 1) * 3) / (max_d - 1)).min(3) as u8
        };
        snap.active_days += usize::from(total > 0);
        snap.total_events += total;
        snap.antseed_colony_events += antseed_colony;
        snap.other_work_events += other_work;
        snap.days.push(WorkHeatmapDay {
            date_utc,
            antseed_colony,
            other_work,
            total,
            level,
        });
    }
    snap
}

pub fn empty_heatmap_28() -> WorkActivityHeatmapSnapshot {
    heatmap_from_counts([0; OVERVIEW_HEATMAP_DAYS])
}

pub fn day_tip(d: &WorkHeatmapDay) -> String {
    if d.total == 0 {
        format!("{} · No recorded activity", d.date_utc)
    } else {
        format!(
            "{} · {} (Colony: {} · Work ops: {})",
            d.date_utc,
            plural(d.total as usize, "event", "events"),
            d.antseed_colony,
            d.other_work
        )
    }
}

pub fn non_empty<'a>(s: &'a str, fb: &'static str) -> &'a str {
    let t = s.trim();
    if t.is_empty() { fb } else { t }
}

pub fn format_colony_session_fields(s: &AntseedColonySessionRecord) -> (String, String, String) {
    let share = s
        .worker_share_bps
        .map(|b| format!(" · {:.1}% share", f64::from(b) / 100.0))
        .unwrap_or_default();
    let title = format!(
        "{} · {}",
        non_empty(&s.service, "Colony session"),
        non_empty(&s.model_id, "Local model")
    );
    let detail = format!(
        "{} · {} · {} · Metered {} · Free {} · Checks {}{share}",
        non_empty(&s.pool_label, "Colony Pool"),
        non_empty(&s.engine, "local engine"),
        if s.e2ee_active {
            "P-256 E2EE"
        } else {
            "Standard"
        },
        format_thousands(s.metered_requests),
        format_thousands(s.free_requests),
        format_thousands(s.health_checks),
    );
    (title, detail, s.phase.clone())
}

pub fn read_colony_join_file(path: &Path) -> Result<(String, String), String> {
    let Some(bytes) = read_bounded_regular_file_if_present(
        path,
        cloak_core::colony_e2e::COLONY_MAX_JOIN_ARCHIVE_BYTES as u64,
        "colony-join-file",
    )
    .map_err(|e| format!("Could not read Join file: {e}"))?
    else {
        return Err("Selected Join file no longer exists.".into());
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Join file".into());
    let text = cloak_core::colony_e2e::read_join_text_from_bytes(&bytes)?;
    Ok((text, name))
}

/// Checks whether the local Malibu owner-only control Unix socket is alive and strictly owned
/// by the current OS user with non-world/group-writable permissions.
pub fn is_verified_malibu_owner_socket() -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _};
        let dir = std::env::temp_dir().join("macprovider-cli");
        let sock = dir.join("ctl.sock");
        let Ok(dm) = std::fs::symlink_metadata(&dir) else {
            return false;
        };
        if !dm.file_type().is_dir()
            || !cloak_core::storage::unix_socket_owned_by_self(&dir)
            || (dm.mode() & 0o022) != 0
        {
            return false;
        }
        let Ok(sm) = std::fs::symlink_metadata(&sock) else {
            return false;
        };
        if !sm.file_type().is_socket()
            || !cloak_core::storage::unix_socket_owned_by_self(&sock)
            || (sm.mode() & 0o077) != 0
        {
            return false;
        }
        std::os::unix::net::UnixStream::connect(&sock).is_ok()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AntseedSubTab {
    #[cfg_attr(target_os = "macos", default)]
    Colony,
    #[cfg_attr(not(target_os = "macos"), default)]
    Network,
    Use,
    Serve,
    Ants,
}

impl AntseedSubTab {
    pub const ITEMS: &'static [(Self, &'static str)] = &[
        (Self::Colony, "Colony"),
        (Self::Network, "Network"),
        (Self::Use, "Use"),
        (Self::Serve, "Serve"),
        (Self::Ants, "ANTS"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AntseedOfferSort {
    #[default]
    Price,
    Latency,
    Name,
}

impl AntseedOfferSort {
    pub const ITEMS: &'static [(Self, &'static str)] = &[
        (Self::Price, "Price"),
        (Self::Latency, "Latency"),
        (Self::Name, "Name"),
    ];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntseedOfferSelection {
    pub offer_id: String,
    pub provider_id: String,
    pub model_id: String,
    pub label: String,
    pub price_label: String,
    pub price_micro_usd: u64,
    pub latency_ms: u32,
    pub is_free: bool,
    pub route: Option<String>,
    pub spare_capacity: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct AntseedProjectNav {
    pub active_sub_tab: AntseedSubTab,
    pub network_query: String,
    pub free_only: bool,
    pub sort: AntseedOfferSort,
    pub selected_offer: Option<AntseedOfferSelection>,
}

#[derive(Debug, Clone, Default)]
pub struct AntseedHealthReadout {
    pub health: AntseedOperationalHealthSnapshot,
    pub colony_status: Option<String>,
    pub colony_step: Option<String>,
    pub seller_step: Option<String>,
    pub colony_attestation: Option<String>,
    pub verifier: Option<AntseedVerifierStatus>,
    pub pending_proposals: usize,
    pub buyer_loopback_url: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct AntseedMarketReadout {
    pub offers: Vec<AntseedOfferSelection>,
    pub has_cache: bool,
    pub updated_at: Option<String>,
    pub error: Option<String>,
}

pub fn antseed_health(
    dir: &Path,
    ctx: &DomainMcpCallContext,
) -> Result<AntseedHealthReadout, String> {
    let value = dispatch_antseed_mcp_tool(dir, "cloak_antseed_health", &json!({}), ctx)
        .map_err(|(_, _, m)| m)?;
    let graph = &value["actionGraph"];
    let health = serde_json::from_value(value.get("health").cloned().unwrap_or(Value::Null))
        .unwrap_or_default();
    let verifier = value
        .get("verifier")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok());
    Ok(AntseedHealthReadout {
        health,
        colony_status: vs(&graph["serveColony"], &["status"]),
        colony_step: vs(&graph["serveColony"], &["ownerStep"]),
        seller_step: vs(&graph["serveP2pSeller"], &["ownerStep"]),
        colony_attestation: vs(&value["disclosures"], &["colonyAttestation"]),
        verifier,
        pending_proposals: vu(&value, &["pendingProposalCount"]).unwrap_or(0) as usize,
        buyer_loopback_url: vs(&value, &["buyerLoopbackUrl"])
            .unwrap_or_else(|| ANTSEED_LOOPBACK_V1.into()),
        error: None,
    })
}

pub fn read_antseed_market_cache(
    dir: &Path,
    ctx: &DomainMcpCallContext,
    nav: &AntseedProjectNav,
) -> AntseedMarketReadout {
    let mut out = AntseedMarketReadout::default();
    let args = json!({ "query": nav.network_query, "maxResults": 50 });
    match dispatch_antseed_mcp_tool(dir, "cloak_antseed_market_search", &args, ctx) {
        Ok(value) => {
            out.has_cache = vb(&value, &["cached", "hasMarketCache"]).unwrap_or(false);
            out.updated_at = vs(&value, &["updatedAt"]);
            if let Some(offers) = value.get("offers").and_then(Value::as_array) {
                out.offers = offers.iter().enumerate().map(parse_antseed_offer).collect();
            }
        }
        Err((_, _, message)) => out.error = Some(message),
    }
    filter_and_sort_antseed_offers(&mut out.offers, nav);
    out
}

pub fn normalize_antscan_market(feed: &Value, now_ms: i64) -> Option<Value> {
    let updated = feed["updatedAt"].as_i64()?;
    if feed["status"] != "live" || !(1..=now_ms.saturating_add(300_000)).contains(&updated) {
        return None;
    }
    let offerings = feed["offerings"].as_array()?;
    let sellers = feed["sellers"].as_array().into_iter().flatten();
    let flagged: BTreeSet<_> = sellers
        .filter(|s| s["trust"]["washFlagged"] == true)
        .filter_map(|s| vs(s, &["address"]).map(|a| a.to_ascii_lowercase()))
        .collect();
    let mut offers = Vec::new();
    for v in offerings.iter().filter(|v| v.is_object()).take(250) {
        let o = parse_antseed_offer((offers.len(), v));
        let wash =
            vs(v, &["sellerAddress"]).is_some_and(|a| flagged.contains(&a.to_ascii_lowercase()));
        let spare = vu(v, &["currentLoad"])
            .zip(vu(v, &["maxConcurrency"]))
            .map(|(load, max)| load < max);
        offers.push(json!({
            "id": o.offer_id, "service": o.model_id, "displayName": o.label,
            "sellerName": o.provider_id, "provider": v["provider"], "route": o.route,
            "inputUsdPerMillion": v["inputUsdPerMillion"],
            "outputUsdPerMillion": v["outputUsdPerMillion"],
            "isFree": o.is_free && v["cachedInputUsdPerMillion"].as_f64().unwrap_or(0.0) == 0.0,
            "hasPricedUnits": v["hasPricedUnits"], "spareCapacity": spare.or(o.spare_capacity),
            "categories": v["categories"], "protocols": v["protocols"], "washFlagged": wash,
            "lastSeenAtMs": v["lastSeenAtMs"],
            "reputationScore": v["sellerOnChainReputationScore"],
        }));
    }
    Some(json!({"updatedAt": updated, "status": "live", "offers": offers}))
}

pub fn usd_per_million_to_micros(val: &Value, key: &str) -> Option<u64> {
    let scaled = (val.get(key)?.as_f64()? * 1_000_000.0).round();
    if !scaled.is_finite() || scaled < 0.0 {
        return None;
    }
    format!("{scaled:.0}")
        .parse::<u64>()
        .ok()
        .or(Some(u64::MAX))
}

pub fn parse_antseed_offer((ix, val): (usize, &Value)) -> AntseedOfferSelection {
    let in_u = usd_per_million_to_micros(val, "inputUsdPerMillion");
    let out_u = usd_per_million_to_micros(val, "outputUsdPerMillion");
    let f_free = vb(val, &["isFree"]);
    let (price_micro_usd, is_free, price_label) = if vb(val, &["hasPricedUnits"]) == Some(true) {
        (u64::MAX, false, "Unit pricing".into())
    } else if in_u.is_some() || out_u.is_some() {
        let (im, om) = (in_u.unwrap_or(0), out_u.unwrap_or(0));
        if im == 0 && om == 0 && f_free != Some(false) {
            (0, true, "Free ($0.00)".into())
        } else {
            let label = format!(
                "{} / {} per 1M",
                format_usd_micros(im),
                format_usd_micros(om)
            );
            (im.saturating_add(om), false, label)
        }
    } else {
        (u64::MAX, false, "Price unavailable".into())
    };
    let pks = &[
        "sellerName",
        "peerId",
        "sellerAddress",
        "providerId",
        "provider",
    ];
    let provider_id = vs(val, pks).unwrap_or_else(|| "antseed-peer".into());
    let model_id =
        vs(val, &["service", "modelId", "model"]).unwrap_or_else(|| "unknown-model".into());
    let offer_id = vs(val, &["offerId", "id"])
        .unwrap_or_else(|| format!("{provider_id}:{model_id}:{}", ix + 1));
    let label = vs(val, &["serviceDisplayName", "label", "name", "displayName"])
        .unwrap_or_else(|| model_id.clone());
    let latency_ms = vu(val, &["latencyMs"])
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    AntseedOfferSelection {
        route: vs(val, &["route"]).or_else(|| {
            let peer = vs(val, &["peerId"])?;
            Some(format!("{peer}@{}", vs(val, &["service"])?))
        }),
        spare_capacity: vb(val, &["spareCapacity"]),
        offer_id,
        provider_id,
        model_id,
        label,
        price_label,
        price_micro_usd,
        latency_ms,
        is_free,
    }
}

pub fn filter_and_sort_antseed_offers(
    offers: &mut Vec<AntseedOfferSelection>,
    nav: &AntseedProjectNav,
) {
    let q = nav.network_query.trim().to_ascii_lowercase();
    offers.retain(|o| {
        let fields = [&o.offer_id, &o.provider_id, &o.model_id, &o.label];
        let mut terms = fields.into_iter().chain(&o.route);
        (!nav.free_only || o.is_free)
            && (q.is_empty() || terms.any(|f| f.to_ascii_lowercase().contains(&q)))
    });
    offers.sort_by(|left, right| {
        match nav.sort {
            AntseedOfferSort::Price => {
                (!left.is_free, left.price_micro_usd).cmp(&(!right.is_free, right.price_micro_usd))
            }
            AntseedOfferSort::Latency => left.latency_ms.cmp(&right.latency_ms),
            AntseedOfferSort::Name => left.label.cmp(&right.label),
        }
        .then_with(|| left.offer_id.cmp(&right.offer_id))
    });
}

/// Preview offers for dev `/break-ui` modes (`1 = Empty`, `2 = One/Demo`, `3 = WorstCase`).
pub fn antseed_preview_offers(mode_tag: u8) -> Vec<AntseedOfferSelection> {
    if mode_tag <= 1 {
        return Vec::new();
    }
    let mk = |parts: [&str; 8]| AntseedOfferSelection {
        route: None,
        spare_capacity: None,
        offer_id: parts[0].into(),
        provider_id: parts[1].into(),
        model_id: parts[2].into(),
        label: parts[3].into(),
        price_label: parts[4].into(),
        price_micro_usd: parts[5].parse().unwrap_or(0),
        latency_ms: parts[6].parse().unwrap_or(0),
        is_free: parts[7] == "1",
    };
    let mut out = vec![
        mk([
            "ant-free-01",
            "peer12D3KooWFree@colony",
            "qwen3-8b-q4",
            "Community Free Relay",
            "Free ($0.00)",
            "0",
            "95",
            "1",
        ]),
        mk([
            "ant-paid-02",
            "peer12D3KooWFast@inference",
            "deepseek-r1-70b",
            "Low-Latency P2P Peer",
            "$0.18",
            "180000",
            "42",
            "0",
        ]),
    ];
    if mode_tag == 3 {
        out.push(mk([
            "ant-worst-03",
            "peer12D3KooWVeryLongUnbreakableIdentifier0123456789@service",
            "nemotron-ultra-253b-fp8",
            "Oversized Preview Offer Label For Narrow Viewport Wrapping",
            "$1.25",
            "1250000",
            "210",
            "0",
        ]));
    }
    out
}

pub fn preview_colony_ledger(worst: bool) -> Option<AntseedColonyLedgerFile> {
    let svc = if worst {
        "qwen3.5-27b-very-long-colony-service-identifier-0123456789"
    } else {
        "qwen3.5-9b"
    };
    let raw = format!(
        concat!(
            r#"{{"schemaVersion":1,"ledgerPresent":true,"settlement":{{"settledClaimableMicroUsd":14820000,"#,
            r#""pendingChannelMicroUsd":1950000,"poolEstTodayMicroUsd":3400000,"poolEst7dMicroUsd":18250000,"#,
            r#""poolEstTotalMicroUsd":62100000,"chainId":8453,"poolContractVerified":true,"#,
            r#""linkedPayoutWallet":"0x42a9000000000000000000000000000000007e3b","#,
            r#""workerAddress":"0x91c0000000000000000000000000000000002f10","lastReportAt":"2026-12-20T18:00:00Z"}},"#,
            r#""sessions":[{{"service":"{0}","poolLabel":"Base Colony Pool (Verified)","modelId":"Qwen3.5-9B-4bit","#,
            r#""engine":"mlx-serve","phase":"sharing","e2eeActive":true,"meteredRequests":148,"freeRequests":19,"#,
            r#""healthChecks":42,"workerShareBps":8500,"memoryLeaseBytes":10737418240,"updatedAt":"2026-12-20T17:58:00Z"}}],"#,
            r#""daily":[{{"dateUtc":"2026-12-20","requestsServed":167,"servingMinutes":310,"settledMicroUsd":3400000}}]}}"#
        ),
        svc
    );
    serde_json::from_str(&raw).ok()
}

pub fn preview_overview_heatmap(mode_tag: u8) -> Option<WorkActivityHeatmapSnapshot> {
    let pat = match mode_tag {
        0 => return None,
        1 => [0; OVERVIEW_HEATMAP_DAYS],
        2 => {
            let mut p = [0; OVERVIEW_HEATMAP_DAYS];
            p[OVERVIEW_HEATMAP_DAYS - 1] = 4;
            p
        }
        _ => [
            0, 2, 4, 1, 6, 8, 3, 0, 5, 9, 12, 7, 4, 2, 1, 6, 11, 15, 9, 5, 3, 2, 8, 14, 18, 12, 9,
            16,
        ],
    };
    Some(heatmap_from_counts(pat))
}

pub const CLI_CMD_TIMEOUT_SECS: u64 = 15;

pub fn antseed_cli_cmd(cli_path: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(cli_path);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

pub fn run_antseed_cli_bounded(
    cli_path: &Path,
    args: &[&str],
    timeout_secs: u64,
) -> Result<String, String> {
    let mut child = spawn_managed_child(antseed_cli_cmd(cli_path, args))
        .map_err(|e| format!("Failed to invoke `{}`: {e}", cli_path.display()))?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let out = child
                    .wait_with_output()
                    .map_err(|e| format!("Failed reading CLI output: {e}"))?;
                let (stdout, stderr) = (
                    String::from_utf8_lossy(&out.stdout).trim().to_owned(),
                    String::from_utf8_lossy(&out.stderr).trim().to_owned(),
                );
                if out.status.success() {
                    return Ok(if stdout.is_empty() { stderr } else { stdout });
                }
                let detail = if !stderr.is_empty() { stderr } else { stdout };
                return Err(if detail.is_empty() {
                    format!("`antseed {}` exited with {}", args.join(" "), out.status)
                } else {
                    detail.chars().take(300).collect()
                });
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(60)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "`antseed {}` timed out after {timeout_secs}s.",
                    args.join(" ")
                ));
            }
        }
    }
}

fn json_str_any(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| v.get(*k)).map(|v| {
        v.as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| v.to_string())
    })
}

pub fn format_buyer_deposit_summary(dep: &Value) -> String {
    let (avail, auth) = (
        json_str_any(dep, &["available", "balance"]),
        dep.get("authorized").and_then(Value::as_bool),
    );
    match (avail, auth) {
        (Some(a), Some(true)) => format!("Deposit {a} · Authorized"),
        (Some(a), Some(false)) => format!("Deposit {a} · Not authorized yet"),
        (Some(a), None) => format!("Deposit {a}"),
        (None, Some(true)) => "Buyer deposit authorized".into(),
        _ => "Deposit watcher reachable".into(),
    }
}

#[derive(Debug, Clone, Default)]
pub struct AntseedWalletCliReadout {
    pub cli_ready: bool,
    pub wallet_address: Option<String>,
    pub usdc_balance: Option<String>,
    pub deposits_available: Option<String>,
    pub deposits_reserved: Option<String>,
    pub eth_gas_balance: Option<String>,
    pub ants_summary: Option<String>,
    pub error: Option<String>,
}

pub fn read_antseed_wallet_cli_status(home: &Path) -> AntseedWalletCliReadout {
    let cli = resolve_antseed_cli_and_node(home);
    let Some(cli_path) = cli.cli_path.as_deref().map(Path::new) else {
        return AntseedWalletCliReadout {
            error: Some(cli.install_hint),
            ..Default::default()
        };
    };
    let mut out = AntseedWalletCliReadout {
        cli_ready: cli.cli_meets_minimum && cli.node_meets_minimum,
        ..Default::default()
    };
    let cli_json = |args: &[&str]| {
        run_antseed_cli_bounded(cli_path, args, 8)
            .ok()
            .and_then(|o| serde_json::from_str::<Value>(&o).ok())
    };
    if let Some(v) = cli_json(&["buyer", "balance", "--json"]) {
        out.wallet_address = json_str_any(&v, &["address"]);
        out.usdc_balance = json_str_any(&v, &["walletUSDC", "usdc", "usdcFormatted", "balance"]);
        out.deposits_available = json_str_any(&v, &["depositsAvailable", "available"]);
        out.deposits_reserved = json_str_any(&v, &["depositsReserved", "reserved"]);
        out.eth_gas_balance = json_str_any(&v, &["eth", "ethFormatted"]);
    }
    if out.wallet_address.is_none()
        && let Some(v) = cli_json(&["buyer", "identity", "list", "--json"])
    {
        out.wallet_address = v
            .pointer("/0/address")
            .or_else(|| v.pointer("/identities/0/address"))
            .or_else(|| v.get("address"))
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    if let Ok(raw) = run_antseed_cli_bounded(cli_path, &["ants", "status", "--json"], 8) {
        out.ants_summary = serde_json::from_str::<Value>(&raw)
            .ok()
            .map(|v| {
                let s =
                    json_str_any(&v, &["staked", "stakedFormatted"]).unwrap_or_else(|| "0".into());
                let c = json_str_any(&v, &["claimable", "rewards"]).unwrap_or_else(|| "0".into());
                format!("Staked: {s} ANTS · Claimable: {c}")
            })
            .or_else(|| Some(raw.chars().take(120).collect()));
    }
    out
}

/// Creates a local Antseed Gateway API key with `--allow-topup` enabled.
/// The returned secret is never logged and must be stored encrypted immediately.
pub fn create_antseed_gateway_topup_key(cli_path: &Path) -> Result<(String, String), String> {
    let raw = run_antseed_cli_bounded(
        cli_path,
        &[
            "gateway",
            "key",
            "create",
            "--label",
            "Cloak",
            "--allow-topup",
            "--json",
        ],
        CLI_CMD_TIMEOUT_SECS,
    )?;
    let val: Value = serde_json::from_str(&raw)
        .map_err(|_| "Unreadable JSON from `antseed gateway key create`.".to_owned())?;
    let id = val
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Antseed gateway did not return a key id.".to_owned())?;
    let secret = val
        .get("apiKey")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Antseed gateway did not return an API key secret.".to_owned())?;
    Ok((id.to_owned(), secret.to_owned()))
}

/// Fetches a one-time owner-only local console/card checkout URL on loopback `:8379`.
pub fn fetch_antseed_console_link(cli_path: &Path) -> Result<String, String> {
    let raw = run_antseed_cli_bounded(
        cli_path,
        &["gateway", "console-link", "--port", "8379", "--json"],
        10,
    )?;
    let val: Value = serde_json::from_str(&raw)
        .map_err(|_| "Unreadable JSON from `antseed gateway console-link`.".to_owned())?;
    let candidate = val
        .get("setupLink")
        .or_else(|| val.get("setup_link"))
        .or_else(|| val.get("recoveryLink"))
        .or_else(|| val.get("url"))
        .or_else(|| val.get("consoleUrl"))
        .and_then(Value::as_str)
        .ok_or_else(|| "Antseed did not return a console URL.".to_owned())?;
    cloak_core::antseed_x402::validate_loopback_console_url(candidate)
}

pub struct AntseedRuntimeHealthArgs<'a> {
    pub cli: &'a AntseedCliDetection,
    pub os_name: &'a str,
    pub buyer_state: &'a str,
    pub seller_state: &'a str,
    pub gateway_state: &'a str,
    pub gateway_topup_enabled: bool,
    pub x402_pending_topup: bool,
    pub colony: &'a ColonyRuntimeSnapshot,
    pub downloaded_cloak_model_count: u32,
}

pub fn build_and_write_antseed_runtime_health(dir: &Path, args: AntseedRuntimeHealthArgs<'_>) {
    let yield_state = if args.colony.phase == "sharing" || args.seller_state == "on" {
        "active"
    } else if args.colony.phase == "paused" {
        "paused"
    } else {
        "inactive"
    };
    let health = AntseedOperationalHealthSnapshot {
        tool_installed: args.cli.cli_installed && args.cli.cli_meets_minimum,
        tool_version: args.cli.cli_version.clone(),
        native_colony_ready: args.os_name == "macos",
        buyer_state: args.buyer_state.to_owned(),
        seller_state: args.seller_state.to_owned(),
        gateway_state: args.gateway_state.to_owned(),
        gateway_topup_enabled: args.gateway_topup_enabled,
        x402_pending_topup: args.x402_pending_topup,
        colony_phase: args.colony.phase.clone(),
        peer_count: None,
        available_model_ids: Vec::new(),
        local_model_count: u32::from(args.downloaded_cloak_model_count > 0),
        downloaded_cloak_model_count: args.downloaded_cloak_model_count,
        colony_memory_lease_bytes: args.colony.memory_lease_bytes,
        host_on_battery: args.colony.host_on_battery,
        host_high_thermal: args.colony.host_high_thermal,
        colony_plan_ready: args.colony.plan_ready,
        external_colony_running: args.colony.external_colony_running,
        colony_free_limit_needed: args.colony.free_limit_needed,
        serving_yield_state: yield_state.into(),
        active_device_reservation: args.colony.memory_lease_id.is_some(),
        last_observed_at: Some(chrono::Utc::now().to_rfc3339()),
    };
    let _ = write_antseed_runtime_health(dir, &health);
}

pub fn resolve_antseed_cli_action_args(
    action: &str,
    amount_usdc: Option<&str>,
) -> Result<Vec<String>, String> {
    const CLI_ACTIONS: &[(&str, [&str; 2])] = &[
        ("authorize_self", ["buyer", "authorize"]),
        ("buyer_withdraw", ["buyer", "withdraw"]),
        ("seller_register", ["seller", "register"]),
        ("stake", ["ants", "stake"]),
        ("extend", ["ants", "extend"]),
        ("max_lock", ["ants", "max-lock"]),
        ("claim_rewards", ["ants", "claim"]),
        ("withdraw", ["ants", "withdraw"]),
    ];
    let (_, base) = CLI_ACTIONS
        .iter()
        .find(|(k, _)| *k == action)
        .ok_or_else(|| format!("Unsupported Antseed execution action: {action}"))?;
    let mut args: Vec<String> = base.iter().map(|s| (*s).to_owned()).collect();
    if let Some(amt) = amount_usdc.map(str::trim).filter(|s| !s.is_empty()) {
        if !amt.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            return Err("Amount must be a plain decimal number.".into());
        }
        args.push("--amount".into());
        args.push(amt.to_owned());
    }
    Ok(args)
}
