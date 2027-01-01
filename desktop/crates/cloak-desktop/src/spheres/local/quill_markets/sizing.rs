//! One point sets the minimum wording score and the share of the paper bankroll.
use super::{
    BANKROLLS, Board, Btn, Change, Format, Lane, Limit, Markets, UiSurface, WorkspaceWindow, money,
};
use cloak_core::predict::GRADES;
use gpui_kit::{component::ActiveTheme as _, *};
use std::{cell::Cell, rc::Rc};

fn x(grade: u8) -> f32 {
    f32::from(grade - GRADES[0]) / f32::from(GRADES[2] - GRADES[0])
}

#[derive(Default)]
struct Plot {
    bounds: Cell<Bounds<Pixels>>,
    dragging: Cell<bool>,
    current: Cell<Limit>,
}

impl Plot {
    fn point(&self, p: Point<Pixels>) -> Limit {
        let b = self.bounds.get();
        let horizontal = (p.x - b.left()) / b.size.width;
        let vertical = ((b.bottom() - p.y) / b.size.height).clamp(0., 1.);
        let distance = |g| (x(g) - horizontal).abs();
        let grade = GRADES
            .into_iter()
            .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
            .unwrap();
        let steps = Limit::MAX_BPS / Limit::STEP_BPS;
        Limit {
            grade,
            bps: (vertical * steps as f32).round() as u32 * Limit::STEP_BPS,
        }
    }
}

pub(super) fn chart(
    board: &Board,
    lane: Lane,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> Div {
    let selected = board.limits[lane as usize];
    let mut bank = UiSurface::row_wrap();
    for n in BANKROLLS {
        bank = bank.child(WorkspaceWindow::quill_control(
            format!("paper-{n}"),
            format!("${}", Format::thousands(n.into())),
            Btn::active_kind(n == board.bankroll),
            Markets(Change::Bankroll(n)),
            cx,
        ));
    }

    // Multiple drag or key events can arrive before the next frame.
    // Each render re-syncs the input with the actual saved setting.
    let plot = window
        .use_keyed_state(("quill-sizing", lane as usize), cx, |_, _| {
            Rc::<Plot>::default()
        })
        .read(cx)
        .clone();
    plot.current.set(selected);
    let apply = move |plot: &Plot,
                      this: &mut WorkspaceWindow,
                      next: Limit,
                      cx: &mut Context<WorkspaceWindow>| {
        let previous = plot.current.get();
        if (next.grade, next.bps) == (previous.grade, previous.bps)
            || this.session.read(cx).locked
            || this.is_any_break_ui_active(cx)
        {
            return;
        }
        let result = this
            .service
            .quill_action(Markets(Change::Limit(lane, next)));
        if result.is_ok() {
            plot.current.set(next);
        }
        this.update_local_ui(cx, |ui| ui.quill_notice = result.err());
    };
    let accent = Hsla::from(rgb(if cx.theme().is_dark() {
        0x50a8ff
    } else {
        0x0064c9
    }));
    let muted = cx.theme().muted_foreground;
    let amount = money(board.bankroll * selected.bps / 100);
    let label = format!(
        "{} paper sizing. Minimum match {}. Limit per event {} or {}. Use left and right for match, up and down for share.",
        lane.name(),
        selected.grade,
        Limit::share(selected.bps),
        amount
    );
    let down = plot.clone();
    let keys = plot.clone();
    let layout = plot.clone();
    let end = plot.clone();
    let release = move |_: &MouseUpEvent, _: &mut Window, _: &mut App| end.dragging.set(false);
    let surface = canvas(
        move |bounds, _, _| layout.bounds.set(bounds),
        move |bounds, _, w, _| {
            let point_x = bounds.left() + bounds.size.width * x(selected.grade);
            let point_y = bounds.bottom()
                - bounds.size.height * (selected.bps as f32 / Limit::MAX_BPS as f32);
            w.paint_quad(fill(
                Bounds::new(
                    point(bounds.left(), point_y - px(1.)),
                    size(point_x - bounds.left(), px(2.)),
                ),
                accent,
            ));
            w.paint_quad(fill(
                Bounds::new(
                    point(point_x - px(1.), point_y),
                    size(px(2.), bounds.bottom() - point_y),
                ),
                accent,
            ));
            for (r, color) in [
                (12., accent.opacity(0.17)),
                (8., gpui_kit::white()),
                (6., accent),
            ] {
                let radius = px(r);
                let rect = Bounds::new(
                    point(point_x - radius, point_y - radius),
                    size(radius * 2., radius * 2.),
                );
                w.paint_quad(fill(rect, color).corner_radii(radius));
            }
        },
    )
    .absolute()
    .size_full();

    let mut grid = div()
        .id("paper-sizing-plot")
        .relative()
        .w_full()
        .h(px(154.))
        .text_xs()
        .line_height(px(16.))
        .text_color(muted);
    for pct in 0..=Limit::MAX_BPS / 100 {
        let top = relative(1. - (pct * 100) as f32 / Limit::MAX_BPS as f32);
        grid = grid
            .child(
                div()
                    .absolute()
                    .top(top)
                    .w_full()
                    .h(px(1.))
                    .bg(muted.opacity(0.22)),
            )
            .child(
                div()
                    .absolute()
                    .top(top)
                    .mt(px(-8.))
                    .left(px(-42.))
                    .w(px(30.))
                    .text_right()
                    .child(format!("{pct}%")),
            );
    }
    for grade in GRADES {
        let left = relative(x(grade));
        grid = grid
            .child(
                div()
                    .absolute()
                    .left(left)
                    .h_full()
                    .w(px(1.))
                    .bg(muted.opacity(0.35)),
            )
            .child(
                div()
                    .absolute()
                    .left(left)
                    .ml(px(-17.))
                    .bottom(px(-26.))
                    .w(px(34.))
                    .text_center()
                    .text_color(if grade == selected.grade {
                        accent
                    } else {
                        muted
                    })
                    .child(grade.to_string()),
            );
    }
    let graph = div()
        .id("paper-sizing-control")
        .w_full()
        .p(px(10.))
        .focusable()
        .tab_stop(true)
        .aria_label(label)
        .cursor(CursorStyle::Crosshair)
        .focus_visible(move |s| s.bg(accent.opacity(0.06)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                down.dragging.set(true);
                apply(&down, this, down.point(event.position), cx);
            }),
        )
        .on_mouse_up(MouseButton::Left, release.clone())
        .on_mouse_up_out(MouseButton::Left, release)
        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
            if event.pressed_button != Some(MouseButton::Left) {
                plot.dragging.set(false);
            } else if plot.dragging.get() {
                apply(&plot, this, plot.point(event.position), cx);
            }
        }))
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
            let mut next = keys.current.get();
            let i = GRADES.iter().position(|&g| g == next.grade).unwrap();
            match event.keystroke.key.as_str() {
                "left" => next.grade = GRADES[i.saturating_sub(1)],
                "right" => next.grade = GRADES[(i + 1).min(GRADES.len() - 1)],
                "up" => next.bps = (next.bps + Limit::STEP_BPS).min(Limit::MAX_BPS),
                "down" => next.bps = next.bps.saturating_sub(Limit::STEP_BPS),
                _ => return,
            }
            cx.stop_propagation();
            apply(&keys, this, next, cx);
        }))
        .child(grid.child(surface).test_support());
    let setting = format!(
        "{}  ·  Match ≥ {}",
        Limit::share(selected.bps),
        selected.grade
    );
    let guidance = "Scores reflect forecast wording. 95 includes “likely”, 98 includes projections and 100 requires a direct forecast.";
    UiSurface::col()
        .gap_2()
        .child(
            UiSurface::row_wrap()
                .child(UiSurface::heading_xs("Shared paper bankroll"))
                .child(bank),
        )
        .child(
            UiSurface::row_wrap()
                .justify_between()
                .child(UiSurface::heading_sm(format!(
                    "{}  ·  Up to {amount} per event",
                    lane.name()
                )))
                .child(UiSurface::heading_xs(setting).text_color(accent)),
        )
        .child(UiSurface::quiet("Share per event", cx))
        .child(
            div()
                .w_full()
                .pl(px(34.))
                .pr(px(8.))
                .pb(px(16.))
                .child(graph),
        )
        .child(UiSurface::quiet("Minimum match score", cx).text_center())
        .child(UiSurface::quiet_wrap(
            "Drag the dot or use the arrow keys. At 0%, you only watch.",
            cx,
        ))
        .child(UiSurface::quiet_wrap(guidance, cx))
}
