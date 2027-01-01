//! Authoritative model specs, cross-group search, and side-by-side comparison for Chat's picker.

use super::super::state::{PearlPickerCatalog, h_between, inset_box};
use super::super::{ChatCtx, ChatViewCtx};
use super::{blackthorn_model_choice, local_badge, nanocode};
use crate::spheres::cloud::{CloudProviderKey, LiveProviderModel, live_models_for_provider};
use cloak_core::pearl::PearlCapability;
use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::workspace_agent::catalog::{RouteCatalogDef, route_by_id};
use cloak_desktop_service::domains::workspace_agent::normalize_search_text;
use cloak_desktop_service::{ChatMode, ConversationThread};
use cloak_ui_kit::{Btn, Format, UiSurface};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

pub(super) struct PickerLive {
    pub blackthorn: Vec<String>,
    pub boundless: std::collections::HashMap<
        &'static str,
        Vec<cloak_desktop_service::domains::door_gateway::BoundlessModel>,
    >,
    pub blackthorn_port: u16,
    pub pearl: PearlPickerCatalog,
    pub fluence: std::sync::Arc<[LiveProviderModel]>,
    pub offrouter: std::sync::Arc<[LiveProviderModel]>,
}

impl PickerLive {
    pub(super) fn keyed_models(&self, route: &str) -> &[LiveProviderModel] {
        match route {
            "fluence" => &self.fluence,
            "offrouter" => &self.offrouter,
            _ => &[],
        }
    }
}

pub(super) struct CompareSpec {
    pub route: &'static RouteCatalogDef,
    pub model_id: String,
    pub display_name: String,
    pub chip_label: String,
    pub chip_tip: Option<String>,
    pub selected: bool,
    pub visible_collapsed: bool,
    pub cost: Option<String>,
    pub capabilities: Vec<String>,
}

pub(super) fn load_live(vc: &ChatViewCtx<'_>, cx: &App) -> PickerLive {
    let win_id = vc.parent.read(cx).window_id.clone();
    PickerLive {
        blackthorn: vc.service.blackthorn_live_models(),
        boundless: cloak_desktop_service::domains::boundless_sessions::BoundlessRailKind::ALL
            .iter()
            .map(|rail| {
                (
                    rail.route_id(),
                    vc.parent
                        .read(cx)
                        .boundless_ui
                        .catalog(rail.route_id())
                        .to_vec(),
                )
            })
            .collect(),
        blackthorn_port: vc.service.door_route_settings().blackthorn_port,
        pearl: vc.ui.read(cx).s.picker_pearl.clone(),
        fluence: live_models_for_provider(&win_id, CloudProviderKey::Fluence, vc.sess, cx),
        offrouter: live_models_for_provider(&win_id, CloudProviderKey::OffRouter, vc.sess, cx),
    }
}

pub(super) fn route_haystack(r: &RouteCatalogDef) -> String {
    normalize_search_text(&format!(
        "{} {} {} {} {} {} {}",
        r.route_id,
        r.provider_group,
        r.display_name,
        r.privacy_label,
        r.privacy_tags.join(" "),
        r.destination_host,
        r.retention_summary,
    ))
}

pub(super) fn matches_tokens(route_hay: &str, extra: &str, tokens: &[&str]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let hay = normalize_search_text(extra);
    tokens
        .iter()
        .all(|tok| route_hay.contains(tok) || hay.contains(tok))
}

impl CompareSpec {
    pub(super) fn matches(&self, route_hay: &str, tokens: &[&str], port: u16) -> bool {
        let extra = format!(
            "{} {} {} {}",
            self.display_name,
            self.model_id,
            route_location(self.route, port),
            self.capabilities.join(" "),
        );
        matches_tokens(route_hay, &extra, tokens)
    }
}

pub(super) fn blocked_reason(
    r: &RouteCatalogDef,
    profile: SecurityProfile,
    offline: bool,
) -> Option<&'static str> {
    if r.is_allowed(profile, offline) {
        return None;
    }
    match (offline && (r.is_cloud || r.is_external_loopback), profile) {
        (true, _) => Some("Blocked in Offline mode"),
        (false, SecurityProfile::LocalOnly) => Some("Blocked in Local only profile"),
        (false, SecurityProfile::AnonCloud) => Some("Blocked in Anonymous cloud profile"),
        (false, SecurityProfile::PrivateCloud) => Some("Blocked in current profile"),
    }
}

pub(super) fn pick_spec(
    ctx: &ChatCtx,
    route_id: &'static str,
    mid: &str,
    name: &str,
    w: &mut Window,
    cx: &mut App,
) {
    let par = ctx.parent.read(cx);
    let sess = par.session.read(cx);
    let route = route_by_id(route_id);
    let input = par.chat_input.read(cx);
    if par.is_any_break_ui_active(cx)
        || input.is_composing()
        || sess.locked
        || !route.is_allowed(sess.security_profile, sess.offline_session_enforced)
    {
        return;
    }
    if matches!(route_id, "tempo" | "boundless_x402" | "boundless_key") {
        if !par
            .boundless_ui
            .catalog(route_id)
            .iter()
            .any(|m| m.id == mid)
        {
            return;
        }
        let state = ctx.service.workspace_agent_snapshot();
        let Some(thread) = state.active_thread.as_ref() else {
            return;
        };
        if thread.id != ctx.ui.read(cx).active_draft_thread_id {
            return;
        }
    }
    ctx.pick_route(route_id, mid, name, route.is_cloud, w, cx);
}

fn route_location(r: &RouteCatalogDef, port: u16) -> String {
    match r.route_id {
        "local" => "Local · On this device".into(),
        "blackthorn" => format!("Network via local bridge · 127.0.0.1:{port}"),
        _ if r.is_external_loopback && !r.is_cloud => "Loopback · 127.0.0.1 (external)".into(),
        _ if r.is_external_loopback => format!("Network via loopback · {}", r.destination_host),
        _ if r.requires_tor => format!("Network (Tor) · {}", r.destination_host),
        _ => format!("Network · {}", r.destination_host),
    }
}

fn route_privacy(r: &RouteCatalogDef) -> String {
    if r.privacy_tags.is_empty()
        || (r.privacy_tags.len() == 1 && r.privacy_tags[0].eq_ignore_ascii_case(r.privacy_label))
    {
        r.privacy_label.to_owned()
    } else {
        format!("{} ({})", r.privacy_label, r.privacy_tags.join(" · "))
    }
}

fn fmt_ctx(tokens: u64) -> String {
    if tokens >= 1_000 {
        format!("{}K ctx", tokens / 1_000)
    } else {
        format!("{tokens} ctx")
    }
}

fn is_selected(t: &ConversationThread, route_id: &str, mid: &str, name: &str) -> bool {
    t.selected_route_id == route_id
        && (t.selected_model_id.as_deref() == Some(mid)
            || (t.selected_model_id.is_none() && t.selected_model == name))
}

pub(super) fn route_specs(
    t: &ConversationThread,
    r: &'static RouteCatalogDef,
    vc: &ChatViewCtx<'_>,
    live: &PickerLive,
) -> Vec<CompareSpec> {
    match r.route_id {
        "local" => vc
            .ws
            .local_models
            .iter()
            .map(|m| {
                let sel = t.selected_route_id == "local"
                    && (t.selected_model_id.as_deref().is_some_and(|s| {
                        s.eq_ignore_ascii_case(&m.model_id)
                            || (!m.imported
                                && !m.manifest_name.is_empty()
                                && s.eq_ignore_ascii_case(&m.manifest_name))
                    }) || (t.selected_model_id.is_none()
                        && !t.selected_model.trim().is_empty()
                        && t.selected_model == m.display_name));
                let badge = local_badge(m);
                let mut caps = vec![badge.to_owned()];
                if m.total_bytes > 0 {
                    caps.push(Format::bytes(m.total_bytes));
                }
                if m.context_tokens > 0 {
                    caps.push(fmt_ctx(u64::from(m.context_tokens)));
                }
                if !m.engine.trim().is_empty() {
                    caps.push(m.engine.clone());
                }
                if m.supports_nanocode_tools(None) {
                    caps.push("Tools".into());
                }
                CompareSpec {
                    route: r,
                    model_id: m.model_id.clone(),
                    display_name: m.display_name.clone(),
                    chip_label: format!("{} · {badge}", Format::end_truncate(&m.display_name, 34)),
                    chip_tip: Some(m.display_name.clone()),
                    selected: sel,
                    visible_collapsed: sel || m.installed || m.running,
                    cost: Some("$0 (on-device)".into()),
                    capabilities: caps,
                }
            })
            .collect(),
        "blackthorn" if !live.blackthorn.is_empty() => live
            .blackthorn
            .iter()
            .map(|id| {
                let (mid, name) = blackthorn_model_choice(id);
                let sel = is_selected(t, r.route_id, &mid, &name);
                CompareSpec {
                    route: r,
                    model_id: mid,
                    display_name: name,
                    chip_label: format!("{id} · Live"),
                    chip_tip: Some(id.clone()),
                    selected: sel,
                    visible_collapsed: true,
                    cost: None,
                    capabilities: vec!["Live bridge".into()],
                }
            })
            .collect(),
        "pearl" if live.pearl.models.is_some() => live
            .pearl
            .models
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|m| {
                let sid = format!("pearl:{}", m.id);
                let sel = t.selected_route_id == "pearl"
                    && (t.selected_model_id.as_deref() == Some(sid.as_str())
                        || t.selected_model_id.as_deref() == Some(m.id.as_str()));
                let ok_f = |v: Option<f64>| v.filter(|n| n.is_finite() && *n >= 0.0);
                let (cin, cout) = (ok_f(m.input_usd_per_mtok), ok_f(m.output_usd_per_mtok));
                let cost = match (cin, cout) {
                    (Some(i), Some(o)) => Some(format!("${i:.2} in / ${o:.2} out per 1M")),
                    (Some(i), None) => Some(format!("${i:.2} in per 1M")),
                    (None, Some(o)) => Some(format!("${o:.2} out per 1M")),
                    (None, None) => None,
                };
                let mut caps = vec!["Cached".to_owned()];
                if let Some(c) = m.context_window.filter(|c| *c > 0) {
                    caps.push(fmt_ctx(c));
                }
                if let Some(q) = m.quantization.as_deref().filter(|s| !s.trim().is_empty()) {
                    caps.push(q.trim().to_owned());
                }
                for cap in &m.capabilities {
                    let tag = match cap {
                        PearlCapability::Tools => Some("Tools"),
                        PearlCapability::Vision => Some("Vision"),
                        PearlCapability::Reasoning => Some("Reasoning"),
                        PearlCapability::StructuredJson => Some("JSON"),
                        PearlCapability::Chat | PearlCapability::Completions => None,
                    };
                    if let Some(l) = tag {
                        caps.push(l.to_owned());
                    }
                }
                let tip = match cost.as_deref() {
                    Some(c) => format!("Cached Pearl model · {c}"),
                    None => "Cached Pearl model".to_owned(),
                };
                CompareSpec {
                    route: r,
                    model_id: sid,
                    display_name: m.id.clone(),
                    chip_label: cin
                        .map_or_else(|| m.id.clone(), |v| format!("{} · ${v:.2}/1M", m.id)),
                    chip_tip: Some(tip),
                    selected: sel,
                    visible_collapsed: true,
                    cost,
                    capabilities: caps,
                }
            })
            .collect(),
        "pearl" => r
            .models
            .iter()
            .map(|m| {
                let mut caps = vec!["Example".to_owned()];
                if m.context_k > 0 {
                    caps.push(format!("{}K ctx", m.context_k));
                }
                caps.push(if m.supports_tools && r.supports_tools {
                    "Tools".into()
                } else {
                    "Text only".into()
                });
                let tip = if live.pearl.has_api_key {
                    "Example entry. Refresh Pearl Models to load available models and rates."
                } else {
                    "Example entry. Set up a Pearl API key to load available models and rates."
                };
                CompareSpec {
                    route: r,
                    model_id: m.id.into(),
                    display_name: m.display_name.into(),
                    chip_label: format!("{} · Example", m.display_name),
                    chip_tip: Some(tip.into()),
                    selected: is_selected(t, r.route_id, m.id, m.display_name),
                    visible_collapsed: true,
                    cost: Some(
                        if live.pearl.has_api_key {
                            "Refresh Pearl to load account pricing"
                        } else {
                            "Add a Pearl API key to see pricing"
                        }
                        .into(),
                    ),
                    capabilities: caps,
                }
            })
            .collect(),
        "tempo" | "boundless_x402" | "boundless_key" => live
            .boundless
            .get(r.route_id)
            .into_iter()
            .flatten()
            .map(|m| {
                let cost = m
                    .pricing
                    .as_ref()
                    .map(|p| format!("${} in / ${} out per 1M", p.input, p.output));
                CompareSpec {
                    route: r,
                    model_id: m.id.clone(),
                    display_name: m.id.clone(),
                    chip_label: m.id.clone(),
                    chip_tip: cost.clone(),
                    selected: is_selected(t, r.route_id, &m.id, &m.id),
                    visible_collapsed: true,
                    cost,
                    capabilities: Vec::new(),
                }
            })
            .collect(),
        "fluence" | "offrouter" if !live.keyed_models(r.route_id).is_empty() => live
            .keyed_models(r.route_id)
            .iter()
            .filter(|m| t.mode != ChatMode::Agent || m.tools != Some(false))
            .enumerate()
            .map(|(index, m)| {
                let sid = format!("{}:{}", r.route_id, m.id);
                let sel = is_selected(t, r.route_id, &sid, &m.display_name)
                    || is_selected(t, r.route_id, &m.id, &m.display_name);
                let cost = match (
                    m.input_usd_per_mtok.as_deref(),
                    m.output_usd_per_mtok.as_deref(),
                ) {
                    (Some(i), Some(o)) => Some(format!("${i} in / ${o} out per 1M")),
                    (Some(i), None) => Some(format!("${i} in per 1M")),
                    (None, Some(o)) => Some(format!("${o} out per 1M")),
                    (None, None) => None,
                };
                let mut caps: Vec<String> = m.note.iter().cloned().collect();
                if let Some(c) = m.context_window.filter(|c| *c > 0) {
                    caps.push(fmt_ctx(c));
                }
                if let Some(tools) = m.tools {
                    caps.push(if tools { "Tools" } else { "No tools" }.to_owned());
                }
                let chip_label = match m.input_usd_per_mtok.as_deref() {
                    Some(i) => format!("{} · ${i}/1M", Format::end_truncate(&m.display_name, 34)),
                    None => Format::end_truncate(&m.display_name, 38),
                };
                CompareSpec {
                    route: r,
                    model_id: sid,
                    display_name: m.display_name.clone(),
                    chip_label,
                    chip_tip: cost.clone(),
                    selected: sel,
                    visible_collapsed: sel || index < 5,
                    cost,
                    capabilities: caps,
                }
            })
            .collect(),
        _ => r
            .models
            .iter()
            .map(|m| {
                let chip_cost = if m.input_micro_usd_per_1k == 0 {
                    String::new()
                } else {
                    format!(" · {}/1k in", Format::usd_micros(m.input_micro_usd_per_1k))
                };
                let cost = (!matches!(r.route_id, "external_local" | "antseed")).then(|| {
                    if m.input_micro_usd_per_1k == 0 && m.output_micro_usd_per_1k == 0 {
                        "Price unavailable".into()
                    } else {
                        format!(
                            "{} in / {} out per 1k",
                            Format::usd_micros(m.input_micro_usd_per_1k),
                            Format::usd_micros(m.output_micro_usd_per_1k),
                        )
                    }
                });
                let mut caps = Vec::new();
                if m.context_k > 0 {
                    caps.push(format!("{}K ctx", m.context_k));
                }
                caps.push(if m.supports_tools && r.supports_tools {
                    "Tools".into()
                } else {
                    "Text only".into()
                });
                let (model_id, chip_label) = if r.route_id == "external_local" {
                    vc.service
                        .workspace_local_server()
                        .unwrap_or_else(|| (m.id, m.display_name.into()))
                } else {
                    (m.id, format!("{}{chip_cost}", m.display_name))
                };
                let name = if model_id == nanocode::PICKER_ID {
                    nanocode::KIND
                } else {
                    m.display_name
                };
                CompareSpec {
                    route: r,
                    model_id: model_id.into(),
                    display_name: name.into(),
                    selected: is_selected(t, r.route_id, model_id, name)
                        || (model_id == nanocode::PICKER_ID
                            && vc.route == r.route_id
                            && vc.model == name),
                    chip_label,
                    chip_tip: None,
                    visible_collapsed: true,
                    cost,
                    capabilities: caps,
                }
            })
            .collect(),
    }
}

pub(super) fn render_compare_strip(
    open: bool,
    live_specs: &[&CompareSpec],
    port: u16,
    vc: &ChatViewCtx<'_>,
    locked_or_break: bool,
    ctx: &ChatCtx,
    cx: &App,
) -> Option<Stateful<Div>> {
    if !open {
        return None;
    }
    let clear = (!ctx.ui.read(cx).s.picker_compare.is_empty()).then(|| {
        ctx.ui_act("chat-picker-cmp-clear", "Clear", Btn::Ghost, |u| {
            u.s.picker_compare.clear()
        })
    });
    let hide = ctx.ui_act("chat-picker-cmp-done", "Hide", Btn::Ghost, |u| {
        u.s.picker_compare_open = false
    });
    let hdr = h_between(6.)
        .child(UiSurface::heading_xs(format!(
            "Compare models ({}/2)",
            live_specs.len()
        )))
        .child(
            UiSurface::bar()
                .gap_1()
                .when_some(clear, |b, c| b.child(c))
                .child(hide),
        );
    let mut card = inset_box(cx)
        .id("chat-picker-compare-card")
        .gap_1p5()
        .child(hdr);
    if live_specs.is_empty() {
        return Some(card.child(UiSurface::quiet(
            "Click Compare on up to 2 models below to inspect them side by side.",
            cx,
        )));
    }
    let (prof, off) = (vc.sess.security_profile, vc.sess.offline_session_enforced);
    let cols = h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .items_stretch()
        .gap_1p5()
        .children(live_specs.iter().map(|sp| {
            let r = sp.route;
            let (rid, mid, name) = (r.route_id, sp.model_id.clone(), sp.display_name.clone());
            let blocked = blocked_reason(r, prof, off);
            let remaining: Vec<_> = live_specs
                .iter()
                .filter(|s| (s.route.route_id, &s.model_id) != (rid, &mid))
                .map(|s| (s.route.route_id.to_owned(), s.model_id.clone()))
                .collect();
            let rm = ctx
                .ui_act(
                    format!("chat-picker-cmp-rm-{rid}-{mid}"),
                    "Remove",
                    Btn::Ghost,
                    move |u| {
                        u.s.picker_compare.clone_from(&remaining);
                    },
                )
                .accessibility_label(format!(
                    "Remove {} on {} from comparison",
                    sp.display_name, r.display_name
                ));
            let dis = sp.selected || blocked.is_some() || locked_or_break;
            let lbl = if sp.selected {
                "Current"
            } else if blocked.is_some() {
                "Unavailable"
            } else {
                "Use"
            };
            let mut use_btn = ctx
                .btn(
                    format!("chat-picker-cmp-use-{rid}-{mid}"),
                    lbl,
                    if dis { Btn::Ghost } else { Btn::Primary },
                    dis,
                    move |c, w, cx| pick_spec(c, rid, &mid, &name, w, cx),
                )
                .accessibility_label(format!("Use {} on {}", sp.display_name, r.display_name));
            if let Some(reason) = blocked {
                use_btn = use_btn.tooltip(reason);
            }
            let mut rows = vec![
                format!("Runs · {}", route_location(r, port)),
                format!("Privacy · {}", route_privacy(r)),
            ];
            if !r.retention_summary.is_empty() {
                rows.push(r.retention_summary.to_owned());
            }
            if let Some(cost) = &sp.cost {
                rows.push(format!("Cost · {cost}"));
            }
            if !sp.capabilities.is_empty() {
                rows.push(format!("Capabilities · {}", sp.capabilities.join(" · ")));
            }
            if let Some(reason) = blocked {
                rows.push(reason.to_owned());
            }
            v_flex()
                .id(SharedString::from(format!(
                    "chat-picker-cmp-col-{rid}-{}",
                    sp.model_id
                )))
                .flex_1()
                .min_w(px(210.))
                .p_2()
                .gap_1()
                .rounded(px(6.))
                .bg(cx.theme().background)
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    h_between(4.)
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    UiSurface::heading_xs(sp.display_name.clone())
                                        .min_w_0()
                                        .truncate(),
                                )
                                .child(UiSurface::quiet(
                                    format!("{} · {}", r.display_name, r.provider_group),
                                    cx,
                                )),
                        )
                        .child(rm),
                )
                .children(rows.into_iter().map(|line| UiSurface::quiet(line, cx)))
                .child(UiSurface::bar().gap_1().child(use_btn))
        }));
    card = card.child(cols);
    if live_specs.len() == 1 {
        card = card.child(UiSurface::quiet(
            "Select one more model below to compare side by side.",
            cx,
        ));
    }
    Some(card)
}
