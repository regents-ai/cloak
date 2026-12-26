//! Per-tool subagent delegation controls for the Coding Agents `More` drawer
//! (`"codex"` / `"claude-code"`). Explicit user Apply / Restore only; never auto-applies.

use cloak_core::agents::{SubagentDelegationConfig, SubagentDelegationStatus};
use cloak_core::privacy_shield::PrivacyShield;
use cloak_desktop_service::domains::peer_bridge::default_astra_gemini_prompt;
use cloak_ui_kit::{Btn, Format, InputCap, NoticeTone, SectionTabs, StatusPill, UiSurface};
use gpui_kit::component::input::InputState;
use gpui_kit::*;

const EFFORTS: &[(&str, &str)] = &[
    ("minimal", "Min"),
    ("low", "Low"),
    ("medium", "Med"),
    ("high", "High"),
    ("xhigh", "XHigh"),
];

type Draft = (SubagentDelegationConfig, Entity<InputState>);

fn bar() -> Div {
    UiSurface::row_wrap().gap_1p5().items_center()
}

fn safe_model(raw: Option<&str>) -> Option<&str> {
    let s = raw?.trim();
    let ok = !s.is_empty() && s.chars().count() <= 96 && !s.chars().any(char::is_control);
    (ok && PrivacyShield::detect_secrets(s).is_empty()).then_some(s)
}

fn pick_row<V: 'static, T: Copy + PartialEq + 'static>(
    lbl: &'static str,
    (id, items, cur): (&'static str, &[(T, &'static str)], T),
    (dis, d, set): (bool, &Entity<Draft>, fn(&mut SubagentDelegationConfig, T)),
    cx: &mut Context<V>,
) -> Div {
    let d = d.clone();
    let on = move |_: &mut V, v, cx: &mut Context<V>| {
        if !dis {
            d.update(cx, |s, _| set(&mut s.0, v));
            cx.notify();
        }
    };
    let tabs = SectionTabs::view_choices(id, items, cur, on, cx);
    bar().child(UiSurface::quiet(lbl, cx)).child(tabs)
}

fn gemini_cli_subagent_bar<V: 'static>(
    tid: &'static str,
    on_copy: impl Fn(String, &mut V, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    if !cfg!(feature = "pack-peer-bridge") || !matches!(tid, "codex" | "antigravity") {
        return None;
    }
    let prompt = default_astra_gemini_prompt();
    if prompt.is_empty() {
        return None;
    }
    let btn = Btn::view(
        format!("subagent-copy-gemini-{tid}"),
        "Copy Astra + Gemini prompt",
        Btn::Ghost,
        false,
        move |t, cx| on_copy(prompt.clone(), t, cx),
        cx,
    );
    let hint = "Review and stop workers in Quill → Agents.";
    Some(
        UiSurface::sub(cx)
            .id(format!("subagent-gemini-cli-{tid}"))
            .gap_1()
            .child(
                bar()
                    .child(UiSurface::quiet("Gemini CLI (agy) subagents", cx))
                    .child(btn),
            )
            .child(UiSurface::quiet(hint, cx))
            .into_any_element(),
    )
}

/// Renders per-tool subagent delegation controls (`Some(cfg)` = Apply, `None` = Restore).
pub(super) fn subagent_delegation_panel<V: 'static>(
    tid: &'static str,
    status: Option<&SubagentDelegationStatus>,
    (gen_id, dis): (u64, bool),
    on_action: impl Fn(Option<SubagentDelegationConfig>, &mut V, &mut Context<V>) + Clone + 'static,
    on_copy_gemini: impl Fn(String, &mut V, &mut Context<V>) + Clone + 'static,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    if tid == "antigravity" {
        return gemini_cli_subagent_bar(tid, on_copy_gemini, cx);
    }
    if !matches!(tid, "codex" | "claude-code") {
        return None;
    }
    let codex = tid == "codex";
    let status = status?;
    let (cfgd, bak, mut seed) = if codex {
        (
            status.codex_configured,
            status.codex_backup_exists,
            status.config.clone(),
        )
    } else {
        let cfg = SubagentDelegationConfig {
            enabled: status.claude_configured,
            default_subagent_model: status.claude_subagent_model.clone(),
            ..Default::default()
        };
        (status.claude_configured, status.claude_backup_exists, cfg)
    };
    let default_model = Format::pick(codex, "cloak-local-only", "cloak-local");
    let missing = if codex {
        status.codex_missing_profile
    } else {
        None
    };
    if !cfgd && missing.is_none() {
        seed.default_subagent_model = Some(default_model.into());
    }
    let model_id = seed.default_subagent_model.as_deref();
    if model_id.is_some() && safe_model(model_id).is_none() {
        return Some(
            UiSurface::quiet("Review this model name in your coding tool.", cx).into_any_element(),
        );
    }
    let key = format!("subagent-{tid}-{gen_id}");
    let draft = window.use_keyed_state(key, cx, move |w, cx| {
        let model = cx.new(|cx| {
            let mut i = InputCap::capped_input(w, cx, default_model, 96);
            if let Some(m) = seed.default_subagent_model.clone() {
                i.set_value(m, w, cx);
            }
            i
        });
        (seed.clone(), model)
    });
    let (cfg, model) = (draft.read(cx).0.clone(), draft.read(cx).1.clone());
    let (d_on, d_ap, on_res) = (draft.clone(), draft.clone(), on_action.clone());
    let on_v = cx.listener(move |_, v: &bool, _, cx| {
        d_on.update(cx, |s, _| s.0.enabled = *v);
        cx.notify();
    });
    let on_id = format!("subagent-on-{tid}");
    let on_chk = UiSurface::checkbox(on_id, "Enabled", cfg.enabled, dis, on_v);
    let invalid_model = move |enabled, raw: &str| {
        (!raw.trim().is_empty() && safe_model(Some(raw)).is_none())
            || (!codex && enabled && raw.trim().is_empty())
    };
    let on_ap = move |t: &mut V, cx: &mut Context<V>| {
        let (mut next, m) = (d_ap.read(cx).0.clone(), d_ap.read(cx).1.read(cx).value());
        if invalid_model(next.enabled, &m) {
            cx.notify();
            return;
        }
        next.default_subagent_model = safe_model(Some(&m)).map(str::to_owned);
        on_action(Some(next), t, cx);
    };
    let m = model.read(cx).value();
    let invalid = invalid_model(cfg.enabled, &m);
    let apply = Btn::v_primary(
        format!("subagent-apply-{tid}"),
        "Apply",
        dis || invalid,
        on_ap,
        cx,
    );
    let pill = if let Some(profile) = missing {
        Format::pick(
            profile == "cloak_local",
            "Local profile missing",
            "Cloud profile missing",
        )
    } else if cfgd {
        "Configured"
    } else {
        "Not set"
    };
    let tone = if cfgd {
        NoticeTone::LiveGreen
    } else {
        NoticeTone::Neutral
    };
    let title = Format::pick(codex, "Codex split profiles", "Claude subagent");
    let hdr = bar()
        .child(UiSurface::quiet(title, cx))
        .child(StatusPill::label(pill, tone, cx))
        .child(on_chk);
    let inp = UiSurface::flex_input(format!("subagent-model-{tid}"), 160.0, &model, dis);
    let mut act = bar().child(inp).child(apply);
    if bak {
        let id = format!("subagent-restore-{tid}");
        let on_r = move |t: &mut V, cx: &mut Context<V>| on_res(None, t, cx);
        act = act.child(Btn::view(id, "Restore", Btn::Ghost, dis, on_r, cx));
    }
    let pid = format!("subagent-drawer-{tid}");
    let mut panel = UiSurface::sub(cx).id(pid).gap_1p5().child(hdr).child(act);
    if codex {
        let cur = cfg.default_subagent_reasoning_effort.as_deref();
        let eff = EFFORTS
            .iter()
            .find(|(k, _)| cur.is_some_and(|e| k.eq_ignore_ascii_case(e)))
            .map_or("", |(k, _)| *k);
        let er = pick_row(
            "Effort",
            ("sub-eff", EFFORTS, eff),
            (dis, &draft, |c, v| {
                c.default_subagent_reasoning_effort = Some(v.into())
            }),
            cx,
        );
        let hint = match (cfg.enabled, cfgd) {
            (false, _) => "Apply to turn off Cloak’s Codex profiles.",
            (true, false) => "Apply to save both the local and cloud profiles for Codex.",
            (true, true) => "Run `codex exec -p cloak_local` or `codex exec -p cloak_cloud`.",
        };
        panel = panel
            .child(er)
            .child(UiSurface::quiet(hint, cx))
            .children(gemini_cli_subagent_bar(tid, on_copy_gemini, cx));
    }
    Some(panel.into_any_element())
}
