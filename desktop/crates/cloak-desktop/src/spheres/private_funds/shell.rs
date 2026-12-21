//! ONE shared schema-driven `PrivateRailShell` powered by `shared_integration` & `cloak-ui-kit`.

use cloak_core::security_profile::SecurityProfile;
use cloak_core::tor::locate_tor_binary;
use cloak_desktop_service::domains::wallet_review::custody_bridge::probe_private_funds_tor_socks;
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    PrivateFundsPostureDecision, PrivateFundsRailId, PrivateTransportPolicy,
};
use cloak_desktop_service::{LifecycleEvent, ServiceSnapshot};
use cloak_ui_kit::{
    BrandLogo, Btn, LucideIcon, NoticeTone, PrivacyBadgeTone, act_btn, brand_logo, choice_strip,
    col, compact_scroll_tabs, end_truncate, header_bar, horizontal_scroll, human_plural, kv_group,
    list_or_notice, lucide_icon, pick, privacy_pill, quiet_value, row_sub, row_wrap, scroll_pane,
    section_heading_sm, section_heading_xs, sidebar_rail, v_ghost, v_primary, virtual_list_frame,
    vlist_row, wrap_bar,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::Input,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::spheres::shared_integration::{
    PRIVATE_FUNDS_TOR_BADGE, integration_posture_banner, session_fence_matches,
    session_online_unlocked, spawn_bg_fenced,
};
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;

use super::models::PrivateListRow;
use super::state::{
    ActivePrivateModal, PrivateFundsUiState, ensure_window_inputs,
    scrub_owned_clipboard_if_matching, update_window_state, with_window_state,
};

pub(super) fn private_rail_mark(rail: PrivateFundsRailId, size_px: f32, cx: &App) -> AnyElement {
    let dark = cx.theme().is_dark();
    use PrivateFundsRailId as R;
    match rail {
        R::Overview => lucide_icon(LucideIcon::LayoutGrid, size_px).into_any_element(),
        R::PrivacyPoolsV2 => brand_logo(BrandLogo::PrivacyPools, size_px, dark),
        R::Railgun => brand_logo(BrandLogo::Railgun, size_px, dark),
        R::Zcash => brand_logo(BrandLogo::Zcash, size_px, dark),
        R::PqaiEthereum => lucide_icon(LucideIcon::Atom, size_px).into_any_element(),
        R::Tacit => brand_logo(BrandLogo::Tacit, size_px, dark),
        R::Seal => brand_logo(BrandLogo::Seal, size_px, dark),
        R::Aztec => brand_logo(BrandLogo::Aztec, size_px, dark),
        R::Zama => lucide_icon(LucideIcon::FileLock, size_px).into_any_element(),
        R::Monerium => lucide_icon(LucideIcon::Landmark, size_px).into_any_element(),
        R::GnosisVpn => lucide_icon(LucideIcon::ShieldCheck, size_px).into_any_element(),
        R::NativeSignerDefi => lucide_icon(LucideIcon::KeyRound, size_px).into_any_element(),
    }
}

pub(super) fn private_rail_pin_key(
    rail: PrivateFundsRailId,
    pinned: &std::collections::BTreeSet<String>,
) -> Option<&String> {
    let key = rail.key();
    pinned.iter().find(|p| {
        let low = p.to_ascii_lowercase();
        low == key
            || [".", ":", "/"]
                .iter()
                .any(|sep| low.ends_with(&format!("{sep}{key}")))
    })
}

pub(super) fn pf_row(
    title: impl Into<SharedString>,
    sub: impl Into<SharedString>,
    right: impl IntoElement,
    cx: &App,
) -> AnyElement {
    row_sub(title, sub, right, cx)
}

pub(super) fn choice_bar<T: Copy + PartialEq + 'static>(
    prefix: &'static str,
    active: T,
    options: &[(T, &'static str)],
    win_id: &str,
    apply: fn(&mut PrivateFundsUiState, T),
    cx: &mut Context<WorkspaceWindow>,
) -> Div {
    let (wid, weak) = (win_id.to_owned(), cx.weak_entity());
    choice_strip(prefix, options, active, move |val, _, cx| {
        update_window_state(cx, &wid, |s| apply(s, val));
        let _ = weak.update(cx, |_, cx| cx.notify());
    })
}

pub(super) fn input_strip(content: impl IntoElement) -> AnyElement {
    wrap_bar().px_3().py_2().child(content).into_any_element()
}

fn rail_nav_button(
    id: &'static str,
    icon: LucideIcon,
    text: &'static str,
    label: &'static str,
) -> Button {
    Button::new(id)
        .xsmall()
        .ghost()
        .accessibility_label(label)
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(lucide_icon(icon, 13.0))
                .child(div().text_xs().font_medium().child(text)),
        )
}

const TERMS_ROWS: [(&str, &str, &str); 3] = [
    (
        "11 Unified Rails Across macOS, Windows & Linux",
        "Privacy Pools v2, RAILGUN, Zcash, PQAI, Tacit, SEAL, Aztec/zkTLS, Zama, Monerium, Gnosis VPN, Signer & DeFi.",
        "Self-custodial",
    ),
    (
        "Preview & Mainnet Guards",
        "PQAI, SEAL, Aztec, Zama, and Zcash stay locked off mainnet.",
        "Enforced",
    ),
    (
        "Honest Plan vs Execute Separation",
        "Every transfer, revoke, or Safe batch binds an RFC 8785 JCS digest and ApprovalBindingV3.",
        "ERC-7730",
    ),
];

impl WorkspaceWindow {
    fn clear_rail_secrets(&self, reason: &str, cx: &mut Context<Self>) {
        scrub_owned_clipboard_if_matching(cx, &self.window_id, None, &self.service);
        self.service.teardown_custody_sidecars(reason);
    }

    fn select_private_rail(
        &mut self,
        rail: PrivateFundsRailId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if with_window_state(cx, &self.window_id, |s| s.active_rail != rail) {
            self.clear_rail_secrets("Switched Private Funds rail", cx);
        }
        self.switch_private_rail(rail, window, cx);
    }

    fn return_to_overview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.evict_private_funds_qr_slot(cx);
        self.clear_rail_secrets("Returned to Private Funds Overview", cx);
        self.switch_private_rail(PrivateFundsRailId::Overview, window, cx);
    }

    pub(crate) fn private_funds_back_to_overview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let on_rail = with_window_state(cx, &self.window_id, |s| {
            s.terms_accepted && s.active_rail != PrivateFundsRailId::Overview
        });
        if on_rail {
            self.return_to_overview(window, cx);
        }
        on_rail
    }

    pub(super) fn pf_posture_stale(&self, sgen: u64, epoch: u64) -> bool {
        self.current_rail_snapshot(sgen, epoch).is_none()
    }

    fn current_rail_snapshot(&self, sgen: u64, epoch: u64) -> Option<ServiceSnapshot> {
        self.service
            .snapshot()
            .ok()
            .filter(|now| session_fence_matches(now, sgen, epoch, false))
    }

    pub(super) fn refresh_private_rails_runtime_status(&mut self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if !session_online_unlocked(&live) {
            return self.pf_update(cx, |s| s.runtime.status_gen = None);
        }
        let (ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            let seq = s.next_async_seq();
            s.runtime.status_gen = Some(seq);
            (s.ui_generation, seq)
        });
        spawn_bg_fenced(
            cx,
            &self.service,
            (live.service_generation, live.policy_epoch, false),
            |svc| svc.probe_all_private_rails_status(),
            move |this, status, live_ok, cx| {
                let applied = with_window_state(cx, &this.window_id, |s| {
                    if s.runtime.status_gen.take_if(|g| *g == seq).is_none()
                        || !live_ok
                        || s.ui_generation != ui_gen
                    {
                        return false;
                    }
                    s.apply_rails_runtime_status(status);
                    true
                });
                if !live_ok || applied {
                    cx.notify();
                }
                if applied {
                    this.read_pool_status(None, cx);
                }
            },
        );
    }

    pub(super) fn render_terms_gate(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let accept = act_btn(
            "private-terms-accept",
            "Accept & Open Private Funds",
            Btn::Primary,
            cx.listener(|this, _, w, cx| {
                let wid = this.window_id.clone();
                update_window_state(cx, &wid, |s| s.terms_accepted = true);
                ensure_window_inputs(w, cx, &wid);
                this.refresh_all_stores(cx);
                this.refresh_private_rails_runtime_status(cx);
                cx.notify();
            }),
        )
        .small();
        let body = v_flex()
            .max_w(px(640.))
            .gap_3()
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .child("Cloak Private Funds — Self-Custody & Privacy Boundary"),
            )
            .child(integration_posture_banner(
                PRIVATE_FUNDS_TOR_BADGE,
                NoticeTone::SecurityOrange,
                "Independent Private Funds Tor Policy & Hard Teardown",
                "Private Funds enforces its own Tor policy separate from Cloud AI tokens, \
                 locks on leave or rail switch, and clears clipboard secrets.",
                None,
                cx,
            ))
            .child(kv_group("private-terms-items", TERMS_ROWS, cx))
            .child(accept);
        scroll_pane("private-funds-terms-gate").child(body)
    }

    pub(super) fn render_rail_sidebar(
        &self,
        active: PrivateFundsRailId,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let pinned = self.command_wheel_state(cx).pinned_sphere_apps;
        let mut sidebar = sidebar_rail("private-rail-sidebar", 196., cx)
            .p(px(10.))
            .gap(px(3.));
        for &rail in PrivateFundsRailId::ALL {
            let selected = active == rail;
            if rail == PrivateFundsRailId::PrivacyPoolsV2 {
                sidebar = sidebar.child(
                    section_heading_xs("Private Rails")
                        .px(px(10.))
                        .pt(px(12.))
                        .text_color(cx.theme().muted_foreground),
                );
            }
            let label = rail.spec().short_label;
            let row = h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .child(private_rail_mark(rail, 15., cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .truncate()
                        .when(selected, |el| el.font_semibold())
                        .child(label),
                )
                .when(private_rail_pin_key(rail, &pinned).is_some(), |r| {
                    r.child(
                        lucide_icon(LucideIcon::Pin, 11.).text_color(cx.theme().muted_foreground),
                    )
                });
            let button = Button::new(format!("private-rail-nav-{}", rail.key()))
                .w_full()
                .h_auto()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(7.))
                .accessibility_label(label)
                .on_click(cx.listener(move |this, _, w, cx| this.select_private_rail(rail, w, cx)))
                .child(row);
            sidebar = sidebar.child(cloak_ui_kit::sidebar_button(button, selected, cx));
        }
        sidebar
    }

    pub(super) fn render_shared_toolbar(
        &self,
        st: &PrivateFundsUiState,
        sess: &AppSession,
        posture: &PrivateFundsPostureDecision,
        show_sidebar: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        use PrivacyBadgeTone as Tone;
        use PrivateTransportPolicy as Policy;
        let (pill_text, pill_tone) = if sess.offline_session_enforced {
            ("Offline Session", Tone::LocalOnly)
        } else if sess.security_profile == SecurityProfile::LocalOnly {
            ("Local Only · Teardown", Tone::LocalOnly)
        } else if sess.locked {
            ("Locked", Tone::Caution)
        } else {
            match st.active_rail.spec().transport_policy {
                Policy::MandatoryTor if sess.tor_available => {
                    ("Private Funds Tor", Tone::AnonymousTor)
                }
                Policy::MandatoryTor => ("Tor Required", Tone::Caution),
                Policy::HoprMixnetIndependent
                    if sess.security_profile == SecurityProfile::PrivateCloud =>
                {
                    ("HOPR Mixnet", Tone::PrivateCloud)
                }
                Policy::HoprMixnetIndependent => ("All Modes Required", Tone::Caution),
                Policy::AllModesOnly
                    if st.active_rail == PrivateFundsRailId::Monerium
                        && sess.security_profile != SecurityProfile::PrivateCloud =>
                {
                    ("All Modes Required", Tone::Caution)
                }
                Policy::AllModesOnly
                    if st.active_rail == PrivateFundsRailId::Monerium
                        && st.monerium.snapshot.as_ref().is_some_and(|s| !s.use_tor) =>
                {
                    ("Direct HTTPS", Tone::PrivateCloud)
                }
                Policy::AllModesOnly
                    if st.active_rail == PrivateFundsRailId::Monerium && sess.tor_available =>
                {
                    ("Private Funds Tor", Tone::AnonymousTor)
                }
                Policy::AllModesOnly if st.active_rail == PrivateFundsRailId::Monerium => {
                    ("Tor Required", Tone::Caution)
                }
                Policy::AllModesOnly => ("All Modes Policy", Tone::PrivateCloud),
                Policy::OfflineDevnetPreview => ("Offline Devnet", Tone::Neutral),
            }
        };
        let restricted = sess.locked
            || sess.offline_session_enforced
            || sess.security_profile == SecurityProfile::LocalOnly;
        if restricted {
            self.service
                .teardown_custody_sidecars("Private Funds posture restricted");
        }
        if st.pending_clipboard_scrub
            || (st.owned_clipboard_digest.is_some()
                && (restricted || !self.service.has_owned_clipboard_secret()))
        {
            let (wid, svc) = (self.window_id.clone(), self.service.clone());
            cx.defer(move |cx| scrub_owned_clipboard_if_matching(cx, &wid, None, &svc));
        }
        if !st.runtime.status_loaded && st.runtime.status_gen.is_none() && !restricted {
            let scheduled = with_window_state(cx, &self.window_id, |s| {
                if s.runtime.status_loaded || s.runtime.status_gen.is_some() {
                    return false;
                }
                s.runtime.status_gen = Some(s.next_async_seq());
                true
            });
            if scheduled {
                let weak = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ =
                        weak.update(cx, |this, cx| this.refresh_private_rails_runtime_status(cx));
                });
            }
        }
        let (sidebar_open, active) = (!st.sidebar_hidden, st.active_rail);
        let toggle = rail_nav_button(
            "private-toggle-sidebar",
            LucideIcon::PanelLeft,
            pick(sidebar_open, "Hide Rails", "Rails (11)"),
            pick(
                sidebar_open,
                "Hide Private Funds rail sidebar",
                "Show Private Funds rail sidebar",
            ),
        )
        .on_click(cx.listener(|this, _, w, cx| {
            update_window_state(cx, &this.window_id, |s| s.sidebar_hidden ^= true);
            ensure_window_inputs(w, cx, &this.window_id);
            cx.notify();
        }));
        let nav = row_wrap()
            .gap_2()
            .child(toggle)
            .when(active != PrivateFundsRailId::Overview, |row| {
                let back = rail_nav_button(
                    "private-back-overview",
                    LucideIcon::ChevronLeft,
                    "Overview",
                    "Return to Private Funds Overview",
                )
                .on_click(cx.listener(|this, _, w, cx| this.return_to_overview(w, cx)));
                row.child(back)
            })
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(private_rail_mark(active, 16.0, cx))
                    .child(section_heading_sm(active.spec().title)),
            )
            .child(privacy_pill(pill_text, pill_tone, cx));

        use ActivePrivateModal as M;
        let modals = [
            (
                "private-open-seed-recovery",
                "Vault & Seed",
                M::SeedRecovery,
            ),
            ("private-open-clearsign", "Clear-Sign", M::ClearSign),
            ("private-open-hardware", "Hardware", M::HardwareSigner),
            ("private-open-allowances", "Allowances", M::AllowanceManager),
            ("private-open-audit", "Audit", M::PrivacyAudit),
        ];
        let shield = v_ghost(
            "private-toggle-shield",
            pick(st.privacy_shield_hidden, "Show Balances", "Hide Balances"),
            |this: &mut Self, cx| {
                this.evict_private_funds_qr_slot(cx);
                this.pf_update(cx, |s| s.privacy_shield_hidden ^= true);
            },
            cx,
        );
        let lock = act_btn(
            "private-lock-wipe",
            "Lock & Wipe",
            Btn::Danger,
            cx.listener(|this, _, w, cx| {
                this.evict_private_funds_qr_slot(cx);
                this.clear_rail_secrets("Private Funds Lock & Wipe", cx);
                this.lock_and_wipe_private_funds(w, cx);
            }),
        );
        let tour = act_btn(
            "private-open-boundless-tour",
            "Base & Tempo Tour",
            Btn::Ghost,
            cx.listener(|this, _, w, cx| {
                this.open_boundless_tour_dialog(w, cx);
            }),
        );
        let actions = row_wrap()
            .child(tour)
            .child(shield)
            .children(modals.map(|(id, label, modal)| {
                act_btn(
                    id,
                    label,
                    Btn::Ghost,
                    cx.listener(move |this, _: &ClickEvent, w, cx| {
                        ensure_window_inputs(w, cx, &this.window_id);
                        let scan = with_window_state(cx, &this.window_id, |s| {
                            s.focus_modal(modal);
                            modal == M::HardwareSigner && !s.hw.scanned_once
                        });
                        if scan {
                            this.scan_hardware_devices_live(cx);
                        }
                        cx.notify();
                    }),
                )
            }))
            .child(lock);
        col()
            .id("private-shared-toolbar")
            .child(wrap_bar().justify_between().child(nav).child(actions))
            .when(!show_sidebar && sidebar_open, |tb| {
                let items: Vec<_> = PrivateFundsRailId::ALL
                    .iter()
                    .map(|&r| (r, r.spec().short_label))
                    .collect();
                let weak = cx.weak_entity();
                tb.child(horizontal_scroll(compact_scroll_tabs(
                    "private-compact-rails",
                    "private-compact",
                    &items,
                    active,
                    move |rail, w, cx| {
                        let _ = weak.update(cx, |this, cx| this.select_private_rail(rail, w, cx));
                    },
                )))
            })
            .child(self.render_posture_banner(st, sess, posture, cx))
    }

    pub(super) fn request_private_funds_unlock(&mut self, cx: &mut Context<Self>) {
        self.request_verified_unlock(cx);
        let sess = self.session.read(cx).clone();
        if !sess.locked {
            self.funds.update(cx, |f, _| f.deactivated_message = None);
            self.pf_update(cx, |s| {
                s.cs.acks.clear();
                s.cs.staged_effect = None;
                s.status_banner = None;
                s.error_banner = None;
                s.mark_session_synced(&sess);
            });
            self.refresh_private_rails_runtime_status(cx);
        }
    }

    pub(super) fn probe_private_funds_tor_circuit(&mut self, cx: &mut Context<Self>) {
        let live = match self.service.snapshot() {
            Ok(s) => s,
            Err(err) => {
                return self.pf_update(cx, |s| {
                    s.set_error(format!("Cannot inspect Private Funds session: {err}"))
                });
            }
        };
        if !session_online_unlocked(&live) {
            self.service
                .teardown_custody_sidecars("Private Funds Tor probe blocked");
            return self.pf_update(cx, |s| {
                s.set_error(
                    "Private Funds Tor probe blocked while locked, Offline Session, or Local only.",
                );
            });
        }
        let probe_gen = with_window_state(cx, &self.window_id, |s| {
            let g = s.bump_generation();
            s.tor_probe_gen = Some(g);
            g
        });
        cx.notify();
        let (sgen, epoch) = (live.service_generation, live.policy_epoch);
        spawn_bg_fenced(
            cx,
            &self.service,
            (sgen, epoch, false),
            |svc| {
                (
                    probe_private_funds_tor_socks(&svc.data_dir()),
                    locate_tor_binary().is_some(),
                )
            },
            move |this, (endpoint, tor_bin_found), _live_ok, cx| {
                let valid = with_window_state(cx, &this.window_id, |s| {
                    s.tor_probe_gen.take_if(|g| *g == probe_gen).is_some()
                        && s.ui_generation == probe_gen
                });
                let Some(now) = valid
                    .then(|| this.current_rail_snapshot(sgen, epoch))
                    .flatten()
                else {
                    return cx.notify();
                };
                let available = endpoint.is_some();
                this.service
                    .record_private_funds_tor_endpoint(endpoint.clone());
                if available || now.tor_available {
                    let _ = this
                        .service
                        .handle_lifecycle_event(LifecycleEvent::TorAvailabilityChanged(available));
                    this.refresh_all_stores(cx);
                }
                this.pf_update(cx, |s| match endpoint {
                    Some(ep) => s.set_status(format!("Tor proxy reachable ({ep}). This check doesn’t verify circuit isolation.")),
                    None => s.set_error(pick(
                        tor_bin_found,
                        "Managed Tor is installed, but no SOCKS5 proxy accepted authentication \
                         on the managed Unix socket, CLOAK_TOR_SOCKS_PORT, or 127.0.0.1:9050/9150. \
                         Start Cloak's Tor daemon and retry.",
                        "No compatible local Tor SOCKS5 proxy found (and no bundled Tor binary \
                         detected). Start a local Tor SOCKS5 daemon or reinstall Cloak's Tor runtime.",
                    )),
                });
                if available {
                    this.refresh_private_rails_runtime_status(cx);
                }
            },
        );
    }

    fn render_posture_banner(
        &self,
        st: &PrivateFundsUiState,
        sess: &AppSession,
        posture: &PrivateFundsPostureDecision,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tone = if posture.requires_hard_teardown {
            NoticeTone::ErrorRed
        } else if sess.locked || !posture.network_allowed {
            NoticeTone::SecurityOrange
        } else if posture.uses_private_funds_tor {
            NoticeTone::LiveGreen
        } else {
            NoticeTone::InfoBlue
        };
        let action = if sess.locked {
            let w = sess.os_auth_in_progress;
            Some(v_primary(
                "private-unlock-fresh",
                pick(
                    w,
                    "Waiting for Owner Presence…",
                    "Unlock with Fresh Owner Presence",
                ),
                w,
                Self::request_private_funds_unlock,
                cx,
            ))
        } else if !sess.offline_session_enforced
            && sess.security_profile != SecurityProfile::LocalOnly
            && !sess.tor_available
        {
            let p = st.tor_probe_gen.is_some();
            Some(v_primary(
                "private-start-tor",
                pick(p, "Checking Tor Proxy…", "Check Private Funds Tor Proxy"),
                p,
                Self::probe_private_funds_tor_circuit,
                cx,
            ))
        } else {
            None
        };
        col()
            .gap_1p5()
            .child(integration_posture_banner(
                PRIVATE_FUNDS_TOR_BADGE,
                tone,
                posture.headline.clone(),
                posture.detail.clone(),
                action,
                cx,
            ))
            .when(sess.locked, |c| {
                c.child(quiet_value(
                    "Read-only specs stay visible while keys remain sealed.",
                    cx,
                ))
            })
    }

    pub(super) fn render_virtualized_rail_rows(
        &self,
        st: &PrivateFundsUiState,
        heading: &'static str,
        empty_message: &'static str,
        rows: Vec<PrivateListRow>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (total, active_rail, weak_self) = (rows.len(), st.active_rail, cx.weak_entity());
        let empty_sub: SharedString = if st.filter_query.is_empty() {
            "Attach a verified custody sidecar to inspect live entries.".into()
        } else {
            format!("No entries match \"{}\".", st.filter_query).into()
        };
        let list_body = list_or_notice(total == 0, empty_message, empty_sub, cx, |cx| {
            let list = uniform_list(
                format!("private-vlist-{}", active_rail.key()),
                total,
                move |range, _, cx| {
                    range
                        .map(|i| rail_list_row(&rows[i], i, active_rail, &weak_self, cx))
                        .collect()
                },
            )
            .track_scroll(&st.rail_list_scroll)
            .size_full();
            virtual_list_frame(
                format!("private-vframe-{}", active_rail.key()),
                264.0,
                list,
                cx,
            )
        });
        let filter_ctrl = (total > 5 || !st.filter_query.is_empty()).then(|| {
            let field = match st.inputs.as_ref() {
                Some(inp) => div()
                    .w(px(196.))
                    .child(Input::new(&inp.filter).id("pf-row-filter-input"))
                    .into_any_element(),
                None => act_btn(
                    "pf-init-filter",
                    "Filter…",
                    Btn::Ghost,
                    cx.listener(|this, _, w, cx| {
                        ensure_window_inputs(w, cx, &this.window_id);
                        cx.notify();
                    }),
                )
                .into_any_element(),
            };
            row_wrap()
                .child(field)
                .when(!st.filter_query.is_empty(), |r| {
                    r.child(act_btn(
                        "pf-clear-filter",
                        "Clear",
                        Btn::Ghost,
                        cx.listener(|this, _, w, cx| {
                            let ent = with_window_state(cx, &this.window_id, |s| {
                                s.filter_query.clear();
                                s.inputs.as_ref().map(|i| i.filter.clone())
                            });
                            if let Some(e) = ent {
                                e.update(cx, |i, cx| i.set_value(String::new(), w, cx));
                            }
                            cx.notify();
                        }),
                    ))
                })
                .into_any_element()
        });
        col()
            .child(header_bar(
                format!("{heading} ({})", human_plural(total, "entry", "entries")),
                None,
                filter_ctrl,
                cx,
            ))
            .child(list_body)
    }
}

fn rail_list_row(
    row: &PrivateListRow,
    idx: usize,
    rail: PrivateFundsRailId,
    window_view: &WeakEntity<WorkspaceWindow>,
    cx: &App,
) -> Stateful<Div> {
    let details = v_flex()
        .max_w(px(156.))
        .overflow_hidden()
        .items_end()
        .gap_0p5()
        .child(section_heading_xs(end_truncate(&row.trailing_value, 22)).whitespace_nowrap())
        .child(
            div()
                .text_xs()
                .whitespace_nowrap()
                .text_color(rgb(row.status_tone.border_hex(cx.theme().is_dark())))
                .child(row.status_label.clone()),
        );
    let right = h_flex()
        .min_w_0()
        .flex_wrap()
        .justify_end()
        .gap_1p5()
        .items_center()
        .child(details)
        .when_some(row.action_label, |actions, label| {
            let (weak, payload) = (
                window_view.clone(),
                row.action_payload.clone().unwrap_or_default(),
            );
            actions.child(act_btn(
                format!("pf-vrow-act-{}-{idx}", rail.key()),
                label,
                Btn::Ghost,
                move |_, w, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.handle_rail_row_action(rail, label, &payload, w, cx)
                    });
                },
            ))
        });
    vlist_row(
        format!("pf-vrow-{}-{idx}", row.id),
        66.0,
        cx.theme().border,
        end_truncate(&row.primary, 36),
        Some(end_truncate(&row.secondary, 58).into()),
        right,
        cx,
    )
}
