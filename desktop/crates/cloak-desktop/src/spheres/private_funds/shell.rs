//! ONE shared schema-driven `PrivateRailShell` powered by `cloak-ui-kit` primitives.

use cloak_core::security_profile::SecurityProfile;
use cloak_core::tor::locate_tor_binary;
use cloak_desktop_service::domains::wallet_review::custody_bridge::probe_private_funds_tor_socks;
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    PrivateFundsPostureDecision, PrivateFundsRailId, PrivateTransportPolicy,
};
use cloak_desktop_service::{LifecycleEvent, ServiceSnapshot};
use cloak_ui_kit::{
    BrandLogo, Btn, LucideIcon, NoticeTone, PrivacyBadgeTone, act_btn, banner, brand_logo,
    choice_btn, choice_strip, col, end_truncate, header_bar, human_plural, kv_group,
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

pub(super) fn private_rail_mark(rail: PrivateFundsRailId, size_px: f32, cx: &App) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    use PrivateFundsRailId as R;
    match rail {
        R::Overview => lucide_icon(LucideIcon::LayoutGrid, size_px).into_any_element(),
        R::PrivacyPoolsV2 => brand_logo(BrandLogo::PrivacyPools, size_px, is_dark),
        R::Railgun => brand_logo(BrandLogo::Railgun, size_px, is_dark),
        R::Zcash => brand_logo(BrandLogo::Zcash, size_px, is_dark),
        R::PqaiEthereum => lucide_icon(LucideIcon::Atom, size_px).into_any_element(),
        R::Tacit => brand_logo(BrandLogo::Tacit, size_px, is_dark),
        R::Seal => brand_logo(BrandLogo::Seal, size_px, is_dark),
        R::Aztec => brand_logo(BrandLogo::Aztec, size_px, is_dark),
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
            || low.ends_with(&format!(".{key}"))
            || low.ends_with(&format!(":{key}"))
            || low.ends_with(&format!("/{key}"))
    })
}

use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;

use super::models::PrivateListRow;
use super::state::{
    ActivePrivateModal, PrivateFundsUiState, ensure_window_inputs,
    scrub_owned_clipboard_if_matching, update_window_state, with_window_state,
};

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

fn rail_access_restricted(snapshot: &ServiceSnapshot) -> bool {
    snapshot.locked
        || snapshot.offline_session_enforced
        || snapshot.security_profile == SecurityProfile::LocalOnly
}

impl WorkspaceWindow {
    fn clear_rail_secrets(&self, reason: &str, cx: &mut Context<Self>) {
        scrub_owned_clipboard_if_matching(cx, &self.window_id, None, &self.service);
        self.service.teardown_custody_sidecars(reason);
    }

    /// Navigates back to `PrivateFundsRailId::Overview` when viewing an individual rail (`⌘[`).
    pub(crate) fn private_funds_back_to_overview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let on_rail = with_window_state(cx, &self.window_id, |s| {
            s.terms_accepted && s.active_rail != PrivateFundsRailId::Overview
        });
        if on_rail {
            self.switch_private_rail(PrivateFundsRailId::Overview, window, cx);
        }
        on_rail
    }

    pub(super) fn pf_posture_stale(&self, sgen: u64, epoch: u64) -> bool {
        self.current_rail_snapshot(sgen, epoch).is_none()
    }

    fn current_rail_snapshot(&self, sgen: u64, epoch: u64) -> Option<ServiceSnapshot> {
        self.service.snapshot().ok().filter(|now| {
            !rail_access_restricted(now)
                && now.service_generation == sgen
                && now.policy_epoch == epoch
        })
    }

    /// Refreshes sidecar, daemon, and balance status across all 11 rails off the UI thread
    /// with strict generation and policy-epoch fencing.
    pub(super) fn refresh_private_rails_runtime_status(&self, cx: &mut Context<Self>) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        if rail_access_restricted(&live) {
            with_window_state(cx, &self.window_id, |state| state.rails_status_gen = None);
            cx.notify();
            return;
        }
        let win_id = self.window_id.clone();
        let (ui_gen, seq) = with_window_state(cx, &win_id, |s| {
            let seq = s.next_async_seq();
            s.rails_status_gen = Some(seq);
            (s.ui_generation, seq)
        });
        let svc = self.service.clone();
        let sgen = live.service_generation;
        let epoch = live.policy_epoch;
        cx.spawn(async move |weak, cx| {
            let status = cx
                .background_executor()
                .spawn(async move { svc.probe_all_private_rails_status() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let stale = this.pf_posture_stale(sgen, epoch);
                let applied = with_window_state(cx, &win_id, |state| {
                    if state.rails_status_gen != Some(seq) {
                        return false;
                    }
                    if stale {
                        state.rails_status_gen = None;
                        return false;
                    }
                    if state.ui_generation != ui_gen {
                        return false;
                    }
                    state.rails_status_gen = None;
                    state.apply_rails_runtime_status(status);
                    true
                });
                if stale || applied {
                    cx.notify();
                }
                if applied {
                    this.read_pool_status(None, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn render_terms_gate(&self, cx: &mut Context<Self>) -> impl IntoElement {
        scroll_pane("private-funds-terms-gate").child(
            v_flex()
                .max_w(px(640.))
                .gap_3()
                .child(
                    div()
                        .text_lg()
                        .font_semibold()
                        .child("Cloak Private Funds — Self-Custody & Privacy Boundary"),
                )
                .child(banner(
                    NoticeTone::SecurityOrange,
                    "Independent Private Funds Tor Policy & Hard Teardown",
                    "Private Funds enforces its own Tor policy separate from Cloud AI \
                     tokens, locks on leave or rail switch, and clears clipboard secrets.",
                    cx,
                ))
                .child(kv_group(
                    "private-terms-items",
                    [
                        (
                            "11 Unified Rails Across macOS, Windows & Linux",
                            "Privacy Pools v2, RAILGUN, Zcash, PQAI, Tacit, SEAL, Aztec/zkTLS, \
                             Zama, Monerium, Gnosis VPN, Signer & DeFi.",
                            "Self-custodial",
                        ),
                        (
                            "Preview & Mainnet Guards",
                            "PQAI, SEAL, Aztec, Zama, and Zcash stay locked off mainnet; Monerium defaults to Sandbox.",
                            "Enforced",
                        ),
                        (
                            "Honest Plan vs Execute Separation",
                            "Every transfer, revoke, or Safe batch binds an RFC 8785 JCS digest and ApprovalBindingV3.",
                            "ERC-7730",
                        ),
                    ],
                    cx,
                ))
                .child(
                    act_btn(
                        "private-terms-accept",
                        "Accept & Open Private Funds",
                        Btn::Primary,
                        cx.listener(|this, _, window, cx| {
                            let wid = this.window_id.clone();
                            update_window_state(cx, &wid, |s| s.terms_accepted = true);
                            ensure_window_inputs(window, cx, &wid);
                            this.refresh_all_stores(cx);
                            this.refresh_private_rails_runtime_status(cx);
                            cx.notify();
                        }),
                    )
                    .small(),
                ),
        )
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
            let button = Button::new(format!("private-rail-nav-{}", rail.key()))
                .w_full()
                .h_auto()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(7.))
                .accessibility_label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.switch_private_rail(rail, window, cx);
                }))
                .child(
                    h_flex()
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
                        .when(private_rail_pin_key(rail, &pinned).is_some(), |row| {
                            row.child(
                                lucide_icon(LucideIcon::Pin, 11.)
                                    .text_color(cx.theme().muted_foreground),
                            )
                        }),
                );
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
        let needs_scrub = st.pending_clipboard_scrub
            || (st.owned_clipboard_digest.is_some()
                && (restricted || !self.service.has_owned_clipboard_secret()));
        if needs_scrub {
            let wid = self.window_id.clone();
            let svc = self.service.clone();
            cx.defer(move |cx| {
                scrub_owned_clipboard_if_matching(cx, &wid, None, &svc);
            });
        }
        if !st.rails_status_loaded && st.rails_status_gen.is_none() && !restricted {
            let scheduled = with_window_state(cx, &self.window_id, |s| {
                if s.rails_status_loaded || s.rails_status_gen.is_some() {
                    return false;
                }
                let seq = s.next_async_seq();
                s.rails_status_gen = Some(seq);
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
        let toggle = rail_nav_button(
            "private-toggle-sidebar",
            LucideIcon::PanelLeft,
            pick(st.rail_sidebar_open, "Hide Rails", "Rails (11)"),
            pick(
                st.rail_sidebar_open,
                "Hide Private Funds rail sidebar",
                "Show Private Funds rail sidebar",
            ),
        )
        .on_click(cx.listener(|this, _, window, cx| {
            update_window_state(cx, &this.window_id, |state| {
                state.rail_sidebar_open = !state.rail_sidebar_open
            });
            ensure_window_inputs(window, cx, &this.window_id);
            cx.notify();
        }));
        let active = st.active_rail;
        let title = h_flex()
            .items_center()
            .gap_1p5()
            .child(private_rail_mark(active, 16.0, cx))
            .child(section_heading_sm(active.spec().title));
        let navigation = row_wrap()
            .gap_2()
            .child(toggle)
            .when(active != PrivateFundsRailId::Overview, |row| {
                let back = rail_nav_button(
                    "private-back-overview",
                    LucideIcon::ChevronLeft,
                    "Overview",
                    "Return to Private Funds Overview",
                );
                row.child(back.on_click(cx.listener(|this, _, window, cx| {
                    this.switch_private_rail(PrivateFundsRailId::Overview, window, cx)
                })))
            })
            .child(title)
            .child(privacy_pill(pill_text, pill_tone, cx));

        let shield = v_ghost(
            "private-toggle-shield",
            pick(st.privacy_shield_hidden, "Show Balances", "Hide Balances"),
            |this: &mut Self, cx| {
                this.evict_private_funds_qr_slot(cx);
                this.pf_update(cx, |state| {
                    state.privacy_shield_hidden = !state.privacy_shield_hidden
                });
            },
            cx,
        );
        use ActivePrivateModal as Modal;
        let modals = [
            (
                "private-open-seed-recovery",
                "Vault & Seed",
                Modal::SeedRecovery,
            ),
            ("private-open-clearsign", "Clear-Sign", Modal::ClearSign),
            ("private-open-hardware", "Hardware", Modal::HardwareSigner),
            (
                "private-open-allowances",
                "Allowances",
                Modal::AllowanceManager,
            ),
            ("private-open-audit", "Audit", Modal::PrivacyAudit),
        ];
        let mut actions = row_wrap().child(shield);
        for (id, label, modal) in modals {
            let open = cx.listener(move |this, _: &ClickEvent, window, cx| {
                ensure_window_inputs(window, cx, &this.window_id);
                let scan = with_window_state(cx, &this.window_id, |state| {
                    state.focus_modal(modal);
                    modal == Modal::HardwareSigner && !state.hw_scanned_once
                });
                if scan {
                    this.scan_hardware_devices_live(cx);
                }
                cx.notify();
            });
            actions = actions.child(act_btn(id, label, Btn::Ghost, open));
        }
        actions = actions.child(act_btn(
            "private-lock-wipe",
            "Lock & Wipe",
            Btn::Danger,
            cx.listener(|this, _, window, cx| {
                this.evict_private_funds_qr_slot(cx);
                this.clear_rail_secrets("Private Funds Lock & Wipe", cx);
                this.lock_and_wipe_private_funds(window, cx);
            }),
        ));

        col()
            .id("private-shared-toolbar")
            .child(
                wrap_bar()
                    .justify_between()
                    .child(navigation)
                    .child(actions),
            )
            .when(!show_sidebar && st.rail_sidebar_open, |toolbar| {
                let buttons = PrivateFundsRailId::ALL.iter().copied().map(|rail| {
                    div().flex_shrink_0().child(choice_btn(
                        format!("private-compact-{}", rail.key()),
                        rail.spec().short_label,
                        rail == active,
                        cx.listener(move |this, _, window, cx| {
                            this.switch_private_rail(rail, window, cx)
                        }),
                    ))
                });
                toolbar.child(
                    h_flex()
                        .id("private-compact-rails")
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .min_h(rems(2.1))
                        .gap_1()
                        .overflow_x_scroll()
                        .restrict_scroll_to_axis()
                        .on_scroll(|ev, w, cx| {
                            // Keep a horizontal swipe from also scrolling the page vertically.
                            let delta = ev.delta.pixel_delta(w.line_height());
                            if delta.x.abs() > delta.y.abs() {
                                cx.stop_propagation();
                            }
                        })
                        .children(buttons),
                )
            })
            .child(self.render_posture_banner(st, sess, posture, cx))
    }

    pub(super) fn request_private_funds_unlock(&mut self, cx: &mut Context<Self>) {
        self.request_verified_unlock(cx);
        let sess = self.session.read(cx).clone();
        if !sess.locked {
            self.funds.update(cx, |f, _| f.deactivated_message = None);
            self.pf_update(cx, |s| {
                s.clear_sign_acks.clear();
                s.staged_effect = None;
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
                self.pf_update(cx, |s| {
                    s.set_error(format!("Cannot inspect Private Funds session: {err}"));
                });
                return;
            }
        };
        if rail_access_restricted(&live) {
            self.service
                .teardown_custody_sidecars("Private Funds Tor probe blocked");
            self.pf_update(cx, |s| {
                s.set_error(
                    "Private Funds Tor probe blocked while locked, Offline Session, or Local only.",
                );
            });
            return;
        }
        let win_id = self.window_id.clone();
        let probe_gen = with_window_state(cx, &win_id, |s| {
            let g = s.bump_generation();
            s.tor_probe_gen = Some(g);
            g
        });
        cx.notify();
        let data_dir = self.service.data_dir();
        let sgen = live.service_generation;
        let epoch = live.policy_epoch;
        cx.spawn(async move |weak, cx| {
            let (endpoint, tor_bin_found) = cx
                .background_executor()
                .spawn(async move {
                    (
                        probe_private_funds_tor_socks(&data_dir),
                        locate_tor_binary().is_some(),
                    )
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if !with_window_state(cx, &win_id, |state| {
                    state.tor_probe_gen.take_if(|g| *g == probe_gen).is_some()
                        && state.ui_generation == probe_gen
                }) {
                    cx.notify();
                    return;
                }
                let Some(now) = this.current_rail_snapshot(sgen, epoch) else {
                    cx.notify();
                    return;
                };
                let available = endpoint.is_some();
                this.service.record_private_funds_tor_endpoint(endpoint.clone());
                if available || now.tor_available {
                    let event = LifecycleEvent::TorAvailabilityChanged(available);
                    let _ = this.service.handle_lifecycle_event(event);
                    this.refresh_all_stores(cx);
                }
                this.pf_update(cx, |state| {
                    if let Some(ep) = endpoint {
                        state.set_status(format!("Tor proxy reachable ({ep}). This check doesn’t verify circuit isolation."));
                    } else {
                        state.set_error(if tor_bin_found {
                            "Managed Tor is installed, but no SOCKS5 proxy accepted authentication \
                             on the managed Unix socket, CLOAK_TOR_SOCKS_PORT, or 127.0.0.1:9050/9150. \
                             Start Cloak's Tor daemon and retry."
                        } else {
                            "No compatible local Tor SOCKS5 proxy found (and no bundled Tor binary \
                             detected). Start a local Tor SOCKS5 daemon or reinstall Cloak's Tor \
                             runtime."
                        });
                    }
                });
                if available {
                    this.refresh_private_rails_runtime_status(cx);
                }
            });
        })
        .detach();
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
        let notice = banner(tone, posture.headline.clone(), posture.detail.clone(), cx);
        let panel = col().gap_1p5().child(notice);
        if sess.locked {
            let waiting = sess.os_auth_in_progress;
            let unlock = v_primary(
                "private-unlock-fresh",
                pick(
                    waiting,
                    "Waiting for Owner Presence…",
                    "Unlock with Fresh Owner Presence",
                ),
                waiting,
                Self::request_private_funds_unlock,
                cx,
            );
            let hint = quiet_value("Read-only specs stay visible while keys remain sealed.", cx);
            return panel.child(wrap_bar().child(unlock).child(hint));
        }
        let probing = st.tor_probe_gen.is_some();
        let can_probe = !sess.offline_session_enforced
            && sess.security_profile != SecurityProfile::LocalOnly
            && !sess.tor_available;
        panel.when(can_probe, |panel| {
            panel.child(v_primary(
                "private-start-tor",
                pick(
                    probing,
                    "Checking Tor Proxy…",
                    "Check Private Funds Tor Proxy",
                ),
                probing,
                Self::probe_private_funds_tor_circuit,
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
        let total = rows.len();
        let show_filter = total > 5 || !st.filter_query.is_empty();
        let weak_self = cx.weak_entity();
        let active_rail = st.active_rail;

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
                        .map(|index| {
                            rail_list_row(&rows[index], index, active_rail, &weak_self, cx)
                        })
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

        let filter_ctrl = show_filter.then(|| {
            row_wrap()
                .child(if let Some(ref inp) = st.inputs {
                    div()
                        .w(px(196.))
                        .child(Input::new(&inp.filter).id("pf-row-filter-input"))
                        .into_any_element()
                } else {
                    act_btn(
                        "pf-init-filter",
                        "Filter…",
                        Btn::Ghost,
                        cx.listener(|this, _, window, cx| {
                            ensure_window_inputs(window, cx, &this.window_id);
                            cx.notify();
                        }),
                    )
                    .into_any_element()
                })
                .when(!st.filter_query.is_empty(), |r| {
                    r.child(act_btn(
                        "pf-clear-filter",
                        "Clear",
                        Btn::Ghost,
                        cx.listener(|this, _, window, cx| {
                            let ent = with_window_state(cx, &this.window_id, |s| {
                                s.filter_query.clear();
                                s.inputs.as_ref().map(|i| i.filter.clone())
                            });
                            if let Some(e) = ent {
                                e.update(cx, |i, cx| i.set_value(String::new(), window, cx));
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
    let value = section_heading_xs(end_truncate(&row.trailing_value, 22)).whitespace_nowrap();
    let status = div()
        .text_xs()
        .whitespace_nowrap()
        .text_color(rgb(row.status_tone.border_hex(cx.theme().is_dark())))
        .child(row.status_label.clone());
    let details = v_flex()
        .max_w(px(156.))
        .overflow_hidden()
        .items_end()
        .gap_0p5()
        .child(value)
        .child(status);
    let right = h_flex()
        .min_w_0()
        .flex_wrap()
        .justify_end()
        .gap_1p5()
        .items_center()
        .child(details)
        .when_some(row.action_label, |actions, label| {
            let weak = window_view.clone();
            let payload = row.action_payload.clone().unwrap_or_default();
            let id = format!("pf-vrow-act-{}-{idx}", rail.key());
            actions.child(act_btn(id, label, Btn::Ghost, move |_, window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.handle_rail_row_action(rail, label, &payload, window, cx);
                });
            }))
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
