//! Cloud "App backups" UI: live selected provider first and two compact priority/weighted
//! backup tiers backed by `DesktopService::cloud_backup_plan` / `save_cloud_backup_plan`.

use super::super::schema::{CloudProviderKey, CloudProviderSchema};
use super::super::state::{CloudPostureStamp, CloudUiState};
use super::analytics;
use crate::spheres::shared_integration::spawn_bg_ui;
use crate::workspace::WorkspaceWindow;
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::security_profile::{DoorRoute, SecurityProfile};
use cloak_core::state::{CloudBackup, CloudBackupPlan};
use cloak_desktop_service::domains::types::ProviderCooldownSnapshot;
use cloak_ui_kit::{
    BrandMark, BreakUiMode, Btn, Format, LucideIcon, NoticeTone, PageHeader, PostureBanner, Row,
    StatusPill, TierCooldown, UiSurface,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, StyledExt as _, button::Button, h_flex, switch::Switch,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

#[derive(Clone, Copy)]
struct DragBackupRoute(DoorRoute);

struct DragBackupGhost(DoorRoute);

impl Render for DragBackupGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        UiSurface::card("cloud-backup-drag-ghost", cx)
            .py_1()
            .border_color(cx.theme().primary)
            .text_xs()
            .font_medium()
            .shadow_md()
            .child(route_label(self.0))
    }
}

#[derive(Clone, Copy)]
enum BackupEdit {
    Toggle(bool),
    Weighted(usize, bool),
    Move(DoorRoute, usize, usize),
    Step(DoorRoute, bool),
    Weight(DoorRoute, u8),
}

const fn route_label(route: DoorRoute) -> &'static str {
    match route {
        DoorRoute::Tempo => "Boundless Tempo",
        _ => route.short_title(),
    }
}

fn route_mark(route: DoorRoute, size: f32, cx: &App) -> AnyElement {
    let icon = |i| {
        BrandMark::icon(i, size)
            .text_color(cx.theme().foreground)
            .into_any_element()
    };
    if route == DoorRoute::Local {
        return icon(LucideIcon::Laptop);
    }
    CloudProviderKey::ALL
        .iter()
        .copied()
        .find(|k| k.door_routes().contains(&route))
        .map_or_else(
            || icon(LucideIcon::Cloud),
            |k| super::super::cloud_provider_mark(k, size, cx),
        )
}

fn apply_edit(on: bool, plan: &mut CloudBackupPlan, edit: BackupEdit) -> Option<bool> {
    let find = |p: &CloudBackupPlan, route: DoorRoute| {
        p.tiers
            .iter()
            .enumerate()
            .find_map(|(t, rows)| rows.iter().position(|b| b.route == route).map(|i| (t, i)))
    };
    match edit {
        BackupEdit::Toggle(v) => return Some(v),
        BackupEdit::Weighted(t, w) if t < 2 => plan.weighted[t] = w,
        BackupEdit::Move(route, dst_t, dst_i) if dst_t < 2 => {
            let (src_t, src_i) = find(plan, route)?;
            let item = plan.tiers[src_t].remove(src_i);
            let at = dst_i.min(plan.tiers[dst_t].len());
            plan.tiers[dst_t].insert(at, item);
        }
        BackupEdit::Step(route, up) => {
            let (t, i) = find(plan, route)?;
            match (up, t, i) {
                (true, _, i) if i > 0 => plan.tiers[t].swap(i, i - 1),
                (true, 1, 0) => {
                    let item = plan.tiers[1].remove(0);
                    plan.tiers[0].push(item);
                }
                (false, _, i) if i + 1 < plan.tiers[t].len() => plan.tiers[t].swap(i, i + 1),
                (false, 0, i) => {
                    let item = plan.tiers[0].remove(i);
                    plan.tiers[1].insert(0, item);
                }
                _ => return None,
            }
        }
        BackupEdit::Weight(route, w) if (1..=5).contains(&w) => {
            let (t, i) = find(plan, route)?;
            plan.tiers[t][i].weight = w;
        }
        _ => return None,
    }
    Some(on)
}

struct RowCtx<'a> {
    ui: &'a CloudUiState,
    stamp: CloudPostureStamp,
    cooldowns: &'a [ProviderCooldownSnapshot],
    preview: bool,
    dis: bool,
    zkapi_ok: bool,
    accent: Hsla,
    drop_bg: Hsla,
}

impl RowCtx<'_> {
    fn cooldown(&self, route: DoorRoute, cx: &App) -> Option<Div> {
        if self.preview || route == DoorRoute::Local {
            return None;
        }
        if route == DoorRoute::Zkapi && !self.zkapi_ok {
            return Some(TierCooldown::Disabled.pill(cx));
        }
        let via_tor = CloudProviderKey::ALL
            .iter()
            .copied()
            .find(|k| k.door_routes().contains(&route))
            .is_some_and(|k| self.ui.provider_uses_tor(k, self.stamp.effective_profile));
        if via_tor && !self.stamp.tor_available {
            return Some(TierCooldown::Degraded("Tor off".into()).pill(cx));
        }
        match analytics::cooldown_for_routes(&[route], self.cooldowns, true) {
            TierCooldown::Ready | TierCooldown::Configured | TierCooldown::Idle => None,
            cd => Some(cd.pill(cx)),
        }
    }
}

impl WorkspaceWindow {
    fn apply_cloud_backup_edit(&self, edit: BackupEdit, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx)
            || self.service.has_external_readonly_host()
            || self.service.is_fixture_mode()
        {
            return;
        }
        let Some(s) = self.cloud_overview_session(cx) else {
            return;
        };
        if s.offline_session_enforced || s.security_profile != SecurityProfile::PrivateCloud {
            return;
        }
        let (gen_id, epoch) = (s.service_generation, s.policy_epoch);
        let stamp = {
            let st = self.overview_ui_mut(cx);
            if st.backup_save.busy {
                return;
            }
            st.live_stamp(epoch, gen_id, s.security_profile, false, s.tor_available)
        };
        let previous = self.service.cloud_backup_plan();
        let mut next_plan = previous.1.clone();
        let Some(next_on) = apply_edit(previous.0, &mut next_plan, edit) else {
            return;
        };
        if (next_on, &next_plan) == (previous.0, &previous.1) {
            return;
        }
        let op_gen = {
            let st = self.overview_ui_mut(cx);
            st.backup_error = None;
            st.backup_save.begin()
        };
        cx.notify();
        let (next, svc) = ((next_on, next_plan), self.service.clone());
        spawn_bg_ui(
            cx,
            move || svc.save_cloud_backup_plan(gen_id, epoch, previous, next),
            move |this, res, cx| {
                let ok = this.cloud_overview_session(cx).is_some_and(|now| {
                    now.service_generation == gen_id
                        && now.policy_epoch == epoch
                        && !now.offline_session_enforced
                        && now.security_profile == SecurityProfile::PrivateCloud
                });
                let st = this.overview_ui_mut(cx);
                if st.backup_save.finish_if(op_gen) {
                    if ok {
                        st.backup_error = res.err().map(|e| stamp.note(redact_diagnostic_text(&e)));
                    }
                    cx.notify();
                }
            },
        );
    }

    fn backup_btn(
        &self,
        (id, lbl, a11y): (String, &'static str, String),
        (kind, dis, edit): (Btn, bool, BackupEdit),
        cx: &mut Context<Self>,
    ) -> Button {
        Btn::of(
            id,
            lbl,
            kind,
            dis,
            cx.listener(move |this, _, _, cx| this.apply_cloud_backup_edit(edit, cx)),
        )
        .accessibility_label(a11y.clone())
        .tooltip(a11y)
    }

    pub(super) fn render_cloud_backups_section(
        &self,
        ui: &CloudUiState,
        schemas: &[CloudProviderSchema],
        stamp: CloudPostureStamp,
        cooldowns: &[ProviderCooldownSnapshot],
        break_mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sess = self.session.read(cx);
        let (locked, preview) = (sess.locked, break_mode != BreakUiMode::Normal);
        let readonly = self.service.has_external_readonly_host() || self.service.is_fixture_mode();
        let offline = stamp.offline || sess.offline_session_enforced;
        let not_private = stamp.effective_profile != SecurityProfile::PrivateCloud;
        let dis = preview || locked || readonly || offline || not_private || ui.backup_save.busy;
        let (on, plan) = if locked || preview {
            (false, CloudBackupPlan::default())
        } else {
            let (en, p) = self.service.cloud_backup_plan();
            (en && !offline && !not_private, p)
        };
        let (pill_lbl, pill_tone, note) = match () {
            _ if ui.backup_save.busy => ("Saving…", NoticeTone::InfoBlue, None),
            _ if locked && !preview => ("Locked", NoticeTone::Neutral, None),
            _ if preview => (
                "Preview",
                NoticeTone::InfoBlue,
                Some("Preview mode — default backup order shown; changes paused."),
            ),
            _ if offline => (
                "Unavailable",
                NoticeTone::Neutral,
                Some("Unavailable while Offline Session is active."),
            ),
            _ if not_private => (
                "Unavailable",
                NoticeTone::Neutral,
                Some("Applies only under Cloud allowed; pinned and local rules stay unchanged."),
            ),
            _ if readonly => (
                "Read-only",
                NoticeTone::Neutral,
                Some("Read-only session — App backups cannot be modified here."),
            ),
            _ if on => ("On", NoticeTone::LiveGreen, None),
            _ => ("Off", NoticeTone::Neutral, None),
        };
        let toggle = Switch::new("cloud-app-backups-switch")
            .accessibility_id("cloud-app-backups-switch")
            .accessibility_label("Enable App backups for unpinned Connected Apps")
            .checked(on)
            .disabled(dis)
            .on_click(cx.listener(|this, v: &bool, _, cx| {
                this.apply_cloud_backup_edit(BackupEdit::Toggle(*v), cx);
            }));
        let header = PageHeader::new("App backups")
            .compact()
            .subtitle("Connected Apps · before a request is sent")
            .right(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(StatusPill::label(pill_lbl, pill_tone, cx))
                    .child(toggle),
            )
            .render(cx);
        if locked && !preview {
            return UiSurface::col()
                .id("cloud-app-backups-section")
                .gap_2()
                .child(header)
                .child(PostureBanner::note(
                    NoticeTone::Neutral,
                    "App backups hidden",
                    "Unlock Cloak to inspect or change App backups.",
                    cx,
                ));
        }

        let door = (!preview && !offline && stamp.effective_profile != SecurityProfile::LocalOnly)
            .then(|| {
                self.service
                    .door_routing_map_snapshot(stamp.service_generation)
                    .ok()
            })
            .flatten();
        let selected = door
            .as_ref()
            .map(|d| d.default_route)
            .or_else(|| preview.then_some(DoorRoute::Near));
        let rctx = RowCtx {
            ui,
            stamp,
            cooldowns,
            preview,
            dis,
            zkapi_ok: schemas
                .iter()
                .any(|s| s.key == CloudProviderKey::Zkapi && s.platform_supported),
            accent: cx.theme().primary,
            drop_bg: cx.theme().primary.opacity(0.08),
        };
        let empty_sel = Format::pick(
            offline || stamp.effective_profile == SecurityProfile::LocalOnly,
            "Paused (Offline / Local only)",
            "Waiting for Cloak Door",
        );
        let sel_right = UiSurface::row_wrap()
            .gap_1p5()
            .when_some(selected, |r, route| {
                r.child(route_mark(route, 16., cx))
                    .child(div().text_sm().font_medium().child(route.short_title()))
                    .children(rctx.cooldown(route, cx))
            })
            .when(selected.is_none(), |r| {
                r.child(UiSurface::quiet(empty_sel, cx))
            })
            .when(door.as_ref().is_some_and(|d| d.door_paused), |r| {
                r.child(StatusPill::label(
                    "Door paused",
                    NoticeTone::SecurityOrange,
                    cx,
                ))
            });
        let selected_card = UiSurface::group_box("cloud-backups-selected", cx).child(Row::sub(
            "Selected provider",
            "Pinned apps keep their provider. Other apps try their allowed alternatives first.",
            sel_right,
            cx,
        ));
        let tiers = [0usize, 1usize].map(|t| {
            let (rows_data, weighted, n) = (&plan.tiers[t], plan.weighted[t], t + 1);
            let mut mode = |lbl, w| {
                let kind = if weighted == w {
                    Btn::Primary
                } else {
                    Btn::Ghost
                };
                self.backup_btn(
                    (
                        format!("cloud-backup-tier-{n}-{lbl}"),
                        lbl,
                        format!("Set Tier {n} to {lbl}"),
                    ),
                    (kind, dis, BackupEdit::Weighted(t, w)),
                    cx,
                )
                .toggled(weighted == w)
            };
            let head = Row::sub(
                Format::pick(
                    t == 0,
                    "Tier 1 · Primary backups",
                    "Tier 2 · Secondary backups",
                ),
                Format::pick(
                    weighted,
                    "Weighted rotation · 5 min per session",
                    "Priority order · tried top to bottom",
                ),
                h_flex()
                    .gap_1()
                    .child(mode("Priority", false))
                    .child(mode("Weighted", true)),
                cx,
            );
            let rows: Vec<AnyElement> = rows_data
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    self.render_backup_row((t, i, rows_data.len()), *b, weighted, &rctx, cx)
                })
                .collect();
            let body = if rows.is_empty() {
                div()
                    .id(format!("cloud-backup-tier-{n}-empty"))
                    .px_3()
                    .py_3()
                    .child(UiSurface::quiet(
                        "Empty tier. Drag a provider here or use ↑ / ↓ / To Tier.",
                        cx,
                    ))
                    .into_any_element()
            } else {
                UiSurface::group_rows(format!("cloud-backup-tier-{n}-rows"), rows, cx)
                    .border_0()
                    .rounded_none()
                    .into_any_element()
            };
            let (accent, drop_bg) = (rctx.accent, rctx.drop_bg);
            UiSurface::group_box(format!("cloud-backup-tier-{n}"), cx)
                .when(!dis, |el| {
                    el.drag_over::<DragBackupRoute>(move |s, _, _, _| {
                        s.border_color(accent).bg(drop_bg)
                    })
                    .on_drop(cx.listener(
                        move |this, d: &DragBackupRoute, _, cx| {
                            this.apply_cloud_backup_edit(BackupEdit::Move(d.0, t, usize::MAX), cx);
                        },
                    ))
                })
                .child(head)
                .child(UiSurface::divider(cx))
                .child(body)
        });
        let err = ui
            .backup_error
            .as_ref()
            .and_then(|n| n.current(stamp))
            .map(str::to_owned);
        UiSurface::col()
            .id("cloud-app-backups-section")
            .gap_2()
            .child(header)
            .when_some(err, |el, msg| {
                el.child(PostureBanner::note(
                    NoticeTone::SecurityOrange,
                    "Could not save App backups",
                    msg,
                    cx,
                ))
            })
            .when_some(note, |el, msg| {
                el.child(PostureBanner::note(
                    NoticeTone::Neutral,
                    "App backups paused",
                    msg,
                    cx,
                ))
            })
            .child(selected_card)
            .children(tiers)
    }

    fn render_backup_row(
        &self,
        (t, i, len): (usize, usize, usize),
        item: CloudBackup,
        weighted: bool,
        r: &RowCtx<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (route, slug, name) = (item.route, item.route.as_str(), route_label(item.route));
        let (can_up, can_down, other) = (!(t == 0 && i == 0), !(t == 1 && i + 1 == len), 1 - t);
        let dis = r.dis;
        let weight_ctrl = weighted.then(|| {
            let w = item.weight.clamp(1, 5);
            h_flex()
                .items_center()
                .gap_0p5()
                .child(self.backup_btn(
                    (
                        format!("cloud-backup-wdec-{slug}"),
                        "−",
                        format!("Decrease weight for {name}"),
                    ),
                    (
                        Btn::Ghost,
                        dis || w <= 1,
                        BackupEdit::Weight(route, w.saturating_sub(1)),
                    ),
                    cx,
                ))
                .child(div().text_xs().font_medium().px_1().child(format!("{w}×")))
                .child(self.backup_btn(
                    (
                        format!("cloud-backup-winc-{slug}"),
                        "+",
                        format!("Increase weight for {name}"),
                    ),
                    (
                        Btn::Ghost,
                        dis || w >= 5,
                        BackupEdit::Weight(route, w.saturating_add(1)),
                    ),
                    cx,
                ))
        });
        let left = h_flex()
            .flex_1()
            .min_w(px(140.))
            .items_center()
            .gap_2()
            .when(!dis, |el| {
                el.child(
                    BrandMark::icon(LucideIcon::ChevronsUpDown, 12.)
                        .text_color(cx.theme().muted_foreground),
                )
            })
            .child(div().flex_shrink_0().child(route_mark(route, 18., cx)))
            .child(div().text_sm().font_medium().truncate().child(name))
            .children(r.cooldown(route, cx));
        let right = UiSurface::row_wrap()
            .flex_shrink_0()
            .gap_1()
            .children(weight_ctrl)
            .child(self.backup_btn(
                (
                    format!("cloud-backup-up-{slug}"),
                    "↑",
                    format!("Move {name} up"),
                ),
                (Btn::Ghost, dis || !can_up, BackupEdit::Step(route, true)),
                cx,
            ))
            .child(self.backup_btn(
                (
                    format!("cloud-backup-down-{slug}"),
                    "↓",
                    format!("Move {name} down"),
                ),
                (Btn::Ghost, dis || !can_down, BackupEdit::Step(route, false)),
                cx,
            ))
            .child(self.backup_btn(
                (
                    format!("cloud-backup-tier-{slug}"),
                    Format::pick(other == 0, "To Tier 1", "To Tier 2"),
                    format!("Move {name} to Tier {}", other + 1),
                ),
                (Btn::Ghost, dis, BackupEdit::Move(route, other, usize::MAX)),
                cx,
            ));
        let (accent, drop_bg) = (r.accent, r.drop_bg);
        h_flex()
            .id(format!("cloud-backup-row-{slug}"))
            .px_3()
            .py_2()
            .gap_2()
            .items_center()
            .justify_between()
            .flex_wrap()
            .when(!dis, |el| {
                el.cursor_grab()
                    .on_drag(DragBackupRoute(route), |d, _, _, cx| {
                        cx.new(|_| DragBackupGhost(d.0))
                    })
                    .drag_over::<DragBackupRoute>(move |s, _, _, _| {
                        s.bg(drop_bg).border_t_2().border_color(accent)
                    })
                    .on_drop(cx.listener(move |this, d: &DragBackupRoute, _, cx| {
                        cx.stop_propagation();
                        if d.0 != route {
                            this.apply_cloud_backup_edit(BackupEdit::Move(d.0, t, i), cx);
                        }
                    }))
            })
            .child(left)
            .child(right)
            .into_any_element()
    }
}
