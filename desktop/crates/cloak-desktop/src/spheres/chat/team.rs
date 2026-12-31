//! A turn's actual assignments. The strip shows observed events, never inferred progress.
use super::state::TraceOpen;
use cloak_core::agent_home::JobState;
use cloak_desktop_service::WorkspaceMessage;
use cloak_desktop_service::domains::workspace_agent::{
    ChildActivity, ChildRole, WorkTraceStepKind, WorkTraceSummary,
};
use cloak_ui_kit::{BrandMark, Btn, Format, LucideIcon as Icon, ThemeTokens, UiSurface};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, button::ButtonVariants as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

struct Assignment<'a> {
    activity: ChildActivity,
    name: String,
    summary: &'a str,
    icon: Icon,
    color: Hsla,
}

fn mark(role: ChildRole, t: ThemeTokens) -> (Icon, Hsla) {
    use ChildRole::*;
    let (icon, dark, light) = match role {
        Review => (Icon::Eye, 0xaaa4ff, 0x5b57d6),
        Gemini => (Icon::Sparkles, 0x5ca8ff, 0x1d6fe2),
        Codex => (Icon::Terminal, 0x3fd19a, 0x14865f),
        Claude => (Icon::Sun, 0xe59168, 0xb84b2d),
        Antigravity => (Icon::Orbit, 0xb88bff, 0x7c4dff),
        Pi => (Icon::Pi, 0x45c7d4, 0x0f7889),
        Peer => return (Icon::UserRound, t.muted_fg),
        Unknown => return (Icon::Bot, t.muted_fg),
    };
    (icon, rgb(if t.dark { dark } else { light }).into())
}

fn chip(icon: Icon, ink: Hsla, surface: Hsla) -> Div {
    h_flex()
        .size(px(23.))
        .justify_center()
        .flex_shrink_0()
        .rounded_full()
        .bg(surface.blend(ink.opacity(0.16)))
        .border_1()
        .border_color(surface)
        .child(BrandMark::icon(icon, 13.).text_color(ink))
}

impl Assignment<'_> {
    fn priority(&self) -> u8 {
        use JobState::*;
        match self.activity.state {
            Reconciling | StopUnconfirmed | SuspendedOnSleep => 0,
            AwaitingApproval => 1,
            StopRequested => 2,
            Failed | PartialCompleted => 3,
            Running if !self.activity.role.is_peer() => 4,
            Running | Queued | Drafted | Rehearsing => 5,
            Stopped | Cancelled => 6,
            Completed => 7,
        }
    }

    fn handoff(&self) -> String {
        use JobState::*;
        let name = &self.name;
        let summary = self.summary;
        let note = match self.activity.state {
            Completed if self.activity.role == ChildRole::Review => {
                format!("{name} → Quill · {summary}")
            }
            Completed if self.activity.delivered => format!("{name} → Quill · Result passed back"),
            Completed => format!("{name} → Cloak · {summary}"),
            AwaitingApproval if self.activity.sent => format!("{name} → Quill · Review changes"),
            AwaitingApproval => format!(
                "Quill → {name} · Review request {}",
                &self.activity.id.to_string()[..8]
            ),
            Running if self.activity.role == ChildRole::Review => {
                format!("Quill → {name} · Independent review")
            }
            Running => format!("Quill → {name} · {summary}"),
            _ => format!("{name} · {summary}"),
        };
        let seconds = self.activity.elapsed_ms() / 1000;
        if self.activity.started_ms > 0 && seconds > 0 {
            format!("{note} · updated after {seconds}s")
        } else {
            note
        }
    }

    fn row(
        &self,
        open: TraceOpen,
        change: impl Fn(TraceOpen, &mut App) + 'static,
        action: Option<AnyElement>,
        cx: &App,
    ) -> Div {
        let id = self.activity.id;
        let note = self.handoff();
        let pinned = open.pinned == Some(id);
        let label = h_flex()
            .min_w_0()
            .gap_1p5()
            .child(BrandMark::icon(self.icon, 14.).text_color(self.color))
            .child(UiSurface::heading_xs(self.name.clone()).flex_shrink_0())
            .child(UiSurface::quiet_trunc(self.summary.to_owned(), cx));
        let next = TraceOpen {
            pinned: (!pinned).then_some(id),
            ..open
        };
        let toggle = Btn::interactive(format!("team-handoff-{id}"), move |_, _, cx| {
            change(next, cx)
        })
        .ghost()
        .small()
        .max_w_full()
        .min_w_0()
        .aria_expanded(pinned)
        .accessibility_label(note.clone())
        .tooltip(note.clone())
        .child(label);
        let line = UiSurface::row_wrap()
            .justify_between()
            .child(toggle)
            .children(action);
        v_flex().min_w_0().w_full().child(line).when(pinned, |r| {
            r.child(UiSurface::quiet_wrap(note, cx).ml_2().py_1())
        })
    }

    fn lane(&self, end: i64, t: ThemeTokens) -> Option<Div> {
        let a = self.activity;
        if a.started_ms <= 0 || end - a.updated_ms >= 48_000 {
            return None;
        }
        let age = |ms| (end - ms) / 1000;
        let cells = (0..48).rev().map(|i| {
            let bg = if age(a.updated_ms) == i || age(a.started_ms) == i {
                self.color
            } else {
                t.divider.opacity(0.55)
            };
            div().flex_1().h_full().rounded_full().bg(bg)
        });
        Some(h_flex().w_full().h(px(4.)).gap(px(1.5)).children(cells))
    }
}

pub(super) fn render(
    prefix: &str,
    msg: &WorkspaceMessage,
    trace: &WorkTraceSummary,
    open: TraceOpen,
    #[cfg(feature = "pack-peer-bridge")] children: &super::children::ChildControls,
    change: impl Fn(TraceOpen, &mut App) + Clone + 'static,
    (window, cx): (&mut Window, &mut App),
) -> AnyElement {
    let mid = msg.id;
    let t = ThemeTokens::of(cx);
    let mut events = Vec::new();
    let mut counts = std::collections::HashMap::new();
    let team: Vec<_> = trace
        .steps
        .iter()
        .filter_map(|step| {
            let WorkTraceStepKind::Child(mut activity) = step.kind else {
                return None;
            };
            let (icon, color) = mark(activity.role, t);
            activity.updated_ms = activity.updated_ms.max(activity.started_ms);
            if activity.started_ms > 0 {
                events.push((activity.started_ms, color));
                if activity.updated_ms > activity.started_ms {
                    events.push((activity.updated_ms, color));
                }
            }
            let mut summary = step.summary.as_str();
            if !msg.streaming
                && activity.role == ChildRole::Review
                && activity.state == JobState::Running
            {
                activity.state = JobState::Reconciling;
                summary = "Check status";
            }
            let label = activity.role.label();
            let n = counts.entry(label).or_insert(0);
            *n += 1;
            let name = if *n == 1 {
                label.into()
            } else {
                format!("{label} {n}")
            };
            Some(Assignment {
                name,
                activity,
                summary,
                icon,
                color,
            })
        })
        .collect();
    let Some(first) = team.iter().min_by_key(|a| a.priority()) else {
        return div().into_any_element();
    };
    events.sort_by_key(|e| e.0);
    let latest = events.last().map_or(0, |e| e.0);
    let last = events.len().saturating_sub(7);
    let dots = events[last..]
        .iter()
        .map(|&(_, color)| div().size(px(4.)).rounded(px(1.)).bg(color));
    use JobState::*;
    let state = first.activity.state;
    let count = |s| team.iter().filter(|a| a.activity.state == s).count();
    let done = count(Completed);
    let results = || Format::plural(done, "result", "results");
    let waiting = team.iter().filter(|a| a.activity.awaiting_reply()).count();
    let mut status = match state {
        Completed | Stopped | Cancelled if msg.streaming => "Working".into(),
        Completed => results(),
        AwaitingApproval if count(state) > 1 => format!("{} need review", count(state)),
        Running if first.activity.awaiting_reply() && waiting > 1 => format!("{waiting} sent"),
        Cancelled | Stopped | Failed if done > 0 => {
            format!("{} {}", count(state), state.label().to_lowercase())
        }
        _ => first.summary.to_owned(),
    };
    if done > 0 && state != Completed && !msg.streaming {
        status.push_str(&format!(" · {}", results()));
    }
    let ink = match first.priority() {
        0..=2 => cx.theme().warning,
        3 => cx.theme().danger,
        _ => t.muted_fg,
    };
    let quill = || chip(Icon::Feather, t.accent, t.card_surface);
    let icons = team
        .iter()
        .take(3)
        .map(|a| chip(a.icon, a.color, t.card_surface).ml(px(-5.)));
    let chevron = if open.team {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    let strip = h_flex()
        .min_w_0()
        .overflow_hidden()
        .gap(px(2.))
        .children(dots);
    let body = h_flex()
        .min_w_0()
        .gap_1p5()
        .child(h_flex().flex_shrink_0().child(quill()).children(icons))
        .when(team.len() > 3, |v| {
            v.child(UiSurface::quiet(format!("+{}", team.len() - 3), cx).flex_shrink_0())
        })
        .child(UiSurface::heading_xs("Team").flex_shrink_0())
        .child(UiSurface::quiet_trunc(status.clone(), cx).text_color(ink))
        .child(strip)
        .child(BrandMark::icon(chevron, 12.).text_color(t.muted_fg));
    let id = format!("{prefix}-team-{}", team[0].activity.id);
    let focus = window
        .use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone();
    let toggle = change.clone();
    let names = team
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let button = focus.clone();
    let pill = Btn::interactive(format!("{prefix}-team-toggle-{mid}"), move |_, w, cx| {
        w.focus(&button, cx);
        toggle(TraceOpen::team(!open.team), cx)
    })
    .ghost()
    .small()
    .min_h(px(36.))
    .px_2()
    .max_w_full()
    .min_w_0()
    .rounded_full()
    .bg(t.card_surface)
    .border_1()
    .border_color(t.border_subtle)
    .track_focus(&focus)
    .aria_expanded(open.team)
    .accessibility_label(format!("Team ({names}) · {status}"))
    .tooltip(Format::pick(open.team, "Hide team", "Show team"))
    .child(body);
    let wrap = v_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .max_w(px(560.))
        .gap_1()
        .child(h_flex().w_full().min_w_0().child(pill));
    if !open.team {
        return wrap.into_any_element();
    }
    let count = Format::plural(team.len(), "assignment", "assignments");
    let lead = h_flex()
        .gap_1p5()
        .child(quill())
        .child(UiSurface::heading_xs("Quill"));
    let header = super::state::h_between(6.)
        .child(lead)
        .child(UiSurface::quiet(count, cx));
    let rows = team.iter().map(|a| {
        #[cfg(feature = "pack-peer-bridge")]
        let action = children.action(mid, a.activity, &a.name);
        #[cfg(not(feature = "pack-peer-bridge"))]
        let action = None;
        a.row(open, change.clone(), action, cx)
            .children(a.lane(latest, t))
    });
    let panel = UiSurface::rounded(format!("{prefix}-team-panel-{mid}"), cx)
        .role(Role::Region)
        .aria_label("Team activity · 48 seconds to the last update")
        .p_2()
        .gap_1()
        .child(header)
        .children(rows);
    let pinned = team.iter().any(|a| Some(a.activity.id) == open.pinned);
    wrap.child(panel)
        .on_key_down(move |e, w, cx| {
            if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                cx.stop_propagation();
                w.focus(&focus, cx);
                change(
                    TraceOpen {
                        team: pinned,
                        pinned: None,
                        ..open
                    },
                    cx,
                );
            }
        })
        .into_any_element()
}
