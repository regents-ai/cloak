//! ONE shared schema-driven `PrivateRailShell` powered by `shared_integration` & `cloak-ui-kit`.

use cloak_core::security_profile::SecurityProfile;
use cloak_desktop_service::domains::wallet_review::private_funds_policy::{
    PrivateFundsPostureDecision, PrivateFundsRailId, PrivateTransportPolicy,
};
use cloak_desktop_service::{
    DesktopService, LifecycleEvent, PresenceEvidence, ServiceError, ServiceSnapshot,
};
use cloak_platform::chrome::{CloakDestination, PrivateFundsSubRoute as Route};
#[cfg(feature = "pack-private-crypto")]
use cloak_ui_kit::Row;
use cloak_ui_kit::{
    BrandLogo, BrandMark, BreakUiMode, Btn, EmptyState, FormPageBuilder, Format, LucideIcon,
    NavRow, NoticeTone, PageHeader, PostureBanner, PrivacyBadgeTone, SearchInput, SectionTabs,
    SidebarShell, StatusPill, ThemeTokens, UiSurface, VirtualList,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, h_flex, input::InputState, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::spheres::settings::SettingsAnchor;
use crate::spheres::shared_integration::{
    ApprovalArea, PRIVATE_FUNDS_TOR_BADGE, integration_posture_banner, session_online_unlocked,
    spawn_bg_fenced,
};
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;

use super::models::PrivateListRow;
use super::state::{
    ActivePrivateModal, PrivateFundsUiState, ensure_window_inputs,
    scrub_owned_clipboard_if_matching, update_window_state, with_window_state,
};

pub(super) fn private_rail_mark(rail: PrivateFundsRailId, size_px: f32, cx: &App) -> AnyElement {
    use {BrandLogo as L, LucideIcon as I, PrivateFundsRailId as R};
    let logo = |l| BrandMark::logo(l, size_px, cx.theme().is_dark());
    let icon = |i| BrandMark::icon(i, size_px).into_any_element();
    match rail {
        R::Overview => icon(I::LayoutGrid),
        R::PrivacyPoolsV2 => logo(L::PrivacyPools),
        R::Railgun => logo(L::Railgun),
        R::Zcash => logo(L::Zcash),
        R::PqaiEthereum => icon(I::Atom),
        R::Tacit => logo(L::Tacit),
        R::Seal => logo(L::Seal),
        R::Aztec => logo(L::Aztec),
        R::Zama => icon(I::FileLock),
        R::Monerium => icon(I::Landmark),
        R::GnosisVpn => icon(I::ShieldCheck),
        R::Coinbase => super::coinbase_mark(size_px),
        R::NativeSignerDefi => icon(I::KeyRound),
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

pub(super) fn choice_bar<T: Copy + PartialEq + 'static>(
    prefix: &'static str,
    active: T,
    options: &[(T, &'static str)],
    win_id: &str,
    apply: fn(&mut PrivateFundsUiState, T),
    cx: &mut Context<WorkspaceWindow>,
) -> Div {
    let (wid, weak) = (win_id.to_owned(), cx.weak_entity());
    SectionTabs::choices(prefix, options, active, move |val, _, cx| {
        update_window_state(cx, &wid, |s| apply(s, val));
        let _ = weak.update(cx, |_, cx| cx.notify());
    })
}

const TERMS_ROWS: [(&str, &str, &str); 3] = [
    (
        "Your keys",
        "Keep your recovery words safe. Cloak can’t restore them for you.",
        "Self-custody",
    ),
    (
        "Your privacy",
        "Cloak clears open private details when you switch services or leave Money. Use Lock \
         Money to lock now without deleting wallets.",
        "",
    ),
    (
        "Your approval",
        "Check the network, recipient and fees before you sign. Transfers can be irreversible.",
        "",
    ),
];

pub(super) fn defer_pf(
    cx: &mut Context<WorkspaceWindow>,
    f: impl FnOnce(&mut WorkspaceWindow, &mut Context<WorkspaceWindow>) + 'static,
) {
    let weak = cx.weak_entity();
    cx.defer(move |cx| {
        let _ = weak.update(cx, f);
    });
}

pub(super) fn flex_in(id: &'static str, w: f32, state: &Entity<InputState>) -> AnyElement {
    UiSurface::flex_input(id, w, state, false).into_any_element()
}

#[cfg(feature = "pack-private-crypto")]
pub(super) fn indexed_strip<const N: usize>(
    ins: &[Entity<InputState>; N],
    items: &[(&'static str, f32, usize)],
    tail: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    Row::field_strip(
        items
            .iter()
            .map(|&(id, w, ix)| flex_in(id, w, &ins[ix]))
            .chain(tail),
    )
}

#[cfg(feature = "pack-private-crypto")]
pub(super) fn open_inputs_row(
    ttl: impl Into<SharedString>,
    sub: impl Into<SharedString>,
    id: &'static str,
    lbl: &'static str,
    dis: bool,
    ensure: fn(&mut Window, &mut Context<WorkspaceWindow>, &str),
    cx: &Context<WorkspaceWindow>,
) -> AnyElement {
    let cb = cx.listener(move |t, _, w, cx| {
        ensure(w, cx, &t.window_id);
        cx.notify();
    });
    Row::sub(ttl, sub, Btn::of(id, lbl, Btn::Ghost, dis, cb), cx)
}

impl WorkspaceWindow {
    pub(super) fn pf_apply_result<T>(
        &self,
        res: Result<T, ServiceError>,
        ok: impl FnOnce(&mut PrivateFundsUiState, T) -> String,
        cx: &mut Context<Self>,
    ) {
        self.pf_update(cx, |s| match res {
            Ok(v) => {
                let m = ok(s, v);
                s.set_status(m);
            }
            Err(e) => s.set_error(e.to_string()),
        });
    }

    #[cfg(feature = "pack-private-crypto")]
    pub(super) fn pf_rail_result_bg<T: Send + 'static>(
        &self,
        tor: bool,
        slot_of: fn(&mut PrivateFundsUiState) -> &mut Option<u64>,
        refresh_rails: bool,
        work: impl FnOnce(DesktopService) -> Result<T, ServiceError> + Send + 'static,
        ok: impl FnOnce(&mut PrivateFundsUiState, T) -> String + 'static,
        cx: &mut Context<Self>,
    ) {
        let done = move |t: &mut Self, res, cx: &mut Context<Self>| {
            t.pf_apply_result(res, ok, cx);
            if refresh_rails {
                t.refresh_private_rails_runtime_status(cx);
            }
        };
        self.pf_rail_bg(tor, slot_of, work, done, cx);
    }

    pub(super) fn pf_rail_presence<T: Send + 'static>(
        &self,
        prompt: String,
        tor: bool,
        slot_of: fn(&mut PrivateFundsUiState) -> &mut Option<u64>,
        exec: impl FnOnce(DesktopService, PresenceEvidence) -> Result<T, ServiceError> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, ServiceError>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Ok(live) = self.service.snapshot() else {
            return;
        };
        let Some((ui_gen, seq)) = with_window_state(cx, &self.window_id, |s| {
            if slot_of(s).is_some() {
                return None;
            }
            let seq = s.next_async_seq();
            *slot_of(s) = Some(seq);
            Some((s.ui_generation, seq))
        }) else {
            return;
        };
        cx.notify();
        self.pf_presence_op(
            prompt,
            super::PresenceGate {
                fence: (live.service_generation, live.policy_epoch, tor),
                slot_of,
                ui_gen,
                seq,
            },
            |_, _| true,
            exec,
            done,
            cx,
        );
    }

    pub(super) fn clear_rail_secrets(&self, reason: &str, cx: &mut Context<Self>) {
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
        let sub = with_window_state(cx, &self.window_id, |s| s.money_section());
        self.navigate_destination(CloakDestination::PrivateFunds { sub }, window, cx);
    }

    pub(super) fn pf_posture_stale(&self, sgen: u64, epoch: u64) -> bool {
        self.current_rail_snapshot(sgen, epoch).is_none()
    }

    fn current_rail_snapshot(&self, sgen: u64, epoch: u64) -> Option<ServiceSnapshot> {
        self.service
            .snapshot()
            .ok()
            .filter(|now| ApprovalArea::Private.matches(now, sgen, epoch, false))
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
        let accept = Btn::of(
            "private-terms-accept",
            "Accept & Continue",
            Btn::Primary,
            self.is_any_break_ui_active(cx),
            cx.listener(|this, _, w, cx| {
                let wid = this.window_id.clone();
                update_window_state(cx, &wid, |s| s.terms_accepted = true);
                ensure_window_inputs(w, cx, &wid);
                this.refresh_all_stores(cx);
                this.refresh_private_rails_runtime_status(cx);
                cx.notify();
            }),
        )
        .small()
        .px_4()
        .h(px(32.))
        .mx_auto();
        let body = v_flex()
            .w_full()
            .max_w(px(640.))
            .flex_shrink_0()
            .my_auto()
            .gap_3()
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .child("Before you use Money"),
            )
            .child(FormPageBuilder::kv_group(
                "private-terms-items",
                TERMS_ROWS,
                cx,
            ))
            .child(accept);
        UiSurface::scroll_pane("private-funds-terms-gate")
            .items_center()
            .child(body)
    }

    pub(super) fn render_rail_sidebar(
        &self,
        st: &PrivateFundsUiState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = st.active_rail;
        let pinned = self.command_wheel_state(cx).pinned_sphere_apps;
        let mk_row = |rail: PrivateFundsRailId, cx: &mut Context<Self>| {
            let label = rail.spec().short_label;
            NavRow::new(
                format!("private-rail-nav-{}", rail.key()),
                label,
                cx.listener(move |this, _, w, cx| this.select_private_rail(rail, w, cx)),
            )
            .icon(private_rail_mark(rail, 15., cx))
            .selected(active == rail)
            .pinned(private_rail_pin_key(rail, &pinned).is_some())
            .render(cx)
            .into_any_element()
        };
        let destinations = [
            (Route::Overview, "Accounts", LucideIcon::Wallet),
            (Route::Payments, "Payments", LucideIcon::ArrowLeftRight),
            (Route::PrivateMoney, "Private Money", LucideIcon::ShieldLock),
        ]
        .map(|(sub, title, icon)| {
            NavRow::new(
                format!("money-nav-{}", sub.canonical_slug()),
                title,
                cx.listener(move |this, _, w, cx| {
                    this.navigate_destination(CloakDestination::PrivateFunds { sub }, w, cx);
                }),
            )
            .icon(BrandMark::icon(icon, 15.).into_any_element())
            .selected(active == PrivateFundsRailId::Overview && st.money_section() == sub)
            .render(cx)
            .into_any_element()
        });
        let mut sidebar = SidebarShell::new("private-rail-sidebar")
            .width(212.0)
            .section(None, destinations, cx);
        for (accounts, heading) in [(true, "Accounts and wallets"), (false, "Privacy tools")] {
            let rows = PrivateFundsRailId::RAILS_ONLY
                .iter()
                .filter(|&&r| super::is_account(r) == accounts)
                .map(|&r| mk_row(r, cx))
                .collect::<Vec<_>>();
            sidebar = sidebar.section(Some(heading), rows, cx);
        }
        sidebar.render(cx)
    }

    pub(super) fn money_workbench(
        &self,
        st: &PrivateFundsUiState,
        sess: &AppSession,
        posture: &PrivateFundsPostureDecision,
        show_sidebar: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> cloak_ui_kit::VaultWorkbench {
        use {PrivacyBadgeTone as T, PrivateTransportPolicy as P};
        let (pill_text, pill_tone) = if sess.offline_session_enforced {
            ("Offline Session", T::LocalOnly)
        } else if sess.security_profile == SecurityProfile::LocalOnly {
            ("Local only", T::LocalOnly)
        } else if sess.private_locked() {
            ("Locked", T::Caution)
        } else {
            let all_modes = sess.security_profile == SecurityProfile::PrivateCloud;
            match st.active_rail.spec().transport_policy {
                P::MandatoryTor if sess.tor_available => ("Private Funds Tor", T::AnonymousTor),
                P::MandatoryTor => ("Tor Required", T::Caution),
                P::HoprMixnetIndependent if all_modes => ("HOPR Mixnet", T::PrivateCloud),
                P::HoprMixnetIndependent => ("Normal Web Required", T::Caution),
                P::AllModesOnly if st.active_rail == PrivateFundsRailId::Monerium => {
                    if !all_modes {
                        ("Normal Web Required", T::Caution)
                    } else if st.monerium_snapshot().is_some_and(|s| !s.use_tor) {
                        ("Direct HTTPS", T::PrivateCloud)
                    } else if sess.tor_available {
                        ("Private Funds Tor", T::AnonymousTor)
                    } else {
                        ("Tor Required", T::Caution)
                    }
                }
                P::AllModesOnly if st.active_rail == PrivateFundsRailId::Coinbase && !all_modes => {
                    ("Normal Web required", T::Caution)
                }
                P::AllModesOnly => ("Normal Web", T::PrivateCloud),
                P::OfflineDevnetPreview => ("Offline Devnet", T::Neutral),
            }
        };
        let restricted = sess.private_locked()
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
            let go = with_window_state(cx, &self.window_id, |s| {
                let need = !s.runtime.status_loaded && s.runtime.status_gen.is_none();
                if need {
                    s.runtime.status_gen = Some(s.next_async_seq());
                }
                need
            });
            if go {
                defer_pf(cx, |this, cx| this.refresh_private_rails_runtime_status(cx));
            }
        }
        let (sidebar_open, active) = (!st.sidebar_hidden, st.active_rail);
        let toggle = Btn::symbol(
            "private-toggle-sidebar",
            Format::pick(sidebar_open, "Hide Money sidebar", "Show Money sidebar"),
            LucideIcon::PanelLeft,
            cx.listener(|this, _, w, cx| {
                update_window_state(cx, &this.window_id, |s| s.sidebar_hidden ^= true);
                ensure_window_inputs(w, cx, &this.window_id);
                cx.notify();
            }),
        );
        let coinbase = active == PrivateFundsRailId::Coinbase;
        let nav = UiSurface::row_wrap()
            .gap_2()
            .when(window.viewport_size().width >= px(900.), |nav| {
                nav.child(toggle)
            })
            .when(active != PrivateFundsRailId::Overview, |row| {
                row.child(Btn::symbol(
                    "private-back-overview",
                    Format::pick(
                        super::is_account(active),
                        "Back to Accounts",
                        "Back to Private Money",
                    ),
                    LucideIcon::ChevronLeft,
                    cx.listener(|this, _, w, cx| this.return_to_overview(w, cx)),
                ))
                .child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(private_rail_mark(active, 16.0, cx))
                        .child(UiSurface::heading_sm(active.spec().title))
                        .when(coinbase, |row| {
                            row.children(
                                super::rail_value_card(active).map(|card| card.info_button()),
                            )
                        }),
                )
            })
            .child(StatusPill::privacy(pill_text, pill_tone, cx))
            .children(
                super::rail_value_card(active)
                    .filter(|_| !coinbase)
                    .map(|card| card.guide(cx)),
            );

        use ActivePrivateModal as M;
        let locked = sess.private_locked();
        let modals = [
            (
                "private-open-seed-recovery",
                "Vault & Seed",
                LucideIcon::Vault,
                M::SeedRecovery,
            ),
            (
                "private-open-clearsign",
                "Clear-Sign",
                LucideIcon::FileCheck,
                M::ClearSign,
            ),
            (
                "private-open-hardware",
                "Hardware",
                LucideIcon::Usb,
                M::HardwareSigner,
            ),
            (
                "private-open-allowances",
                "Allowances",
                LucideIcon::ListChecks,
                M::AllowanceManager,
            ),
            (
                "private-open-audit",
                "Audit",
                LucideIcon::ClipboardList,
                M::PrivacyAudit,
            ),
        ];
        let shield = Btn::symbol(
            "private-toggle-shield",
            Format::pick(st.privacy_shield_hidden, "Show balances", "Hide balances"),
            if st.privacy_shield_hidden {
                LucideIcon::Eye
            } else {
                LucideIcon::EyeOff
            },
            cx.listener(|this, _, _, cx| {
                this.evict_private_funds_qr_slot(cx);
                this.pf_update(cx, |s| s.privacy_shield_hidden ^= true);
            }),
        );
        let actions =
            UiSurface::row_wrap()
                .gap_1()
                .child(shield)
                .children(modals.into_iter().filter(|_| !coinbase).map(
                    |(id, label, icon, modal)| {
                        Btn::symbol(
                            id,
                            label,
                            icon,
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
                        .disabled(locked)
                    },
                ))
                .child(
                    Btn::of(
                        "private-lock-wipe",
                        "Lock Money",
                        Btn::Secondary,
                        locked,
                        cx.listener(|this, _, w, cx| {
                            this.evict_private_funds_qr_slot(cx);
                            this.clear_rail_secrets("Private Funds Lock Money", cx);
                            this.lock_and_wipe_private_funds(w, cx);
                        }),
                    )
                    .accessibility_label("Lock Money and clear open private details")
                    .tooltip(
                        "Locks Money and clears open private details from this view. Saved wallets \
                     are not deleted.",
                    ),
                );
        let toolbar = UiSurface::col()
            .id("private-shared-toolbar")
            .when(!show_sidebar, |tb| {
                let groups = [
                    (Route::Overview, "money-accounts", "Accounts".into(), None),
                    (Route::Payments, "money-payments", "Payments".into(), None),
                    (
                        Route::PrivateMoney,
                        "money-private",
                        "Private Money".into(),
                        None,
                    ),
                ];
                tb.child(SectionTabs::segmented(
                    groups,
                    Some(st.money_section()),
                    window.viewport_size().width - px(212.),
                    window,
                    cx,
                    |id, name, active| self.voice_ring(id, name, "tabs", true, active, cx),
                    cx.listener(|this, sub: &Route, w, cx| {
                        this.navigate_destination(
                            CloakDestination::PrivateFunds { sub: *sub },
                            w,
                            cx,
                        );
                    }),
                ))
            })
            .child(UiSurface::bar().justify_between().child(nav).child(actions));
        cloak_ui_kit::VaultWorkbench::new(
            "private-funds-workbench",
            "private-funds-main-pane",
            !show_sidebar,
        )
        .top_toolbar(div().px_3().pt_3().child(toolbar))
        .maybe_header(
            (!coinbase || locked || !posture.network_allowed || posture.requires_hard_teardown)
                .then(|| {
                    self.render_posture_banner(st, sess, posture, cx)
                        .into_any_element()
                }),
        )
    }

    pub(super) fn request_private_funds_unlock(&mut self, cx: &mut Context<Self>) {
        self.request_verified_unlock(cx);
    }

    pub(super) fn probe_private_funds_tor_circuit(&mut self, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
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
            |svc| svc.probe_private_funds_tor_readiness(),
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
                    None => s.set_error(Format::pick(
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
        } else if sess.private_locked() || !posture.network_allowed {
            NoticeTone::SecurityOrange
        } else if posture.uses_private_funds_tor {
            NoticeTone::LiveGreen
        } else {
            NoticeTone::InfoBlue
        };
        let action = if sess.private_locked() {
            let w = sess.os_auth_in_progress;
            Some(Btn::v_primary(
                "private-unlock-fresh",
                Format::pick(w, "Verifying…", "Unlock"),
                w,
                Self::request_private_funds_unlock,
                cx,
            ))
        } else if !sess.offline_session_enforced
            && sess.security_profile == SecurityProfile::LocalOnly
        {
            Some(Btn::act(
                "money-review-connections",
                "Connections…",
                Btn::Secondary,
                cx.listener(|this, _, w, cx| {
                    this.open_settings_at(SettingsAnchor::Connections, w, cx);
                }),
            ))
        } else if !sess.offline_session_enforced
            && st.active_rail != PrivateFundsRailId::Coinbase
            && !sess.tor_available
        {
            let p = st.tor_probe_gen.is_some();
            let dis = p || self.is_any_break_ui_active(cx);
            Some(Btn::v_primary(
                "private-start-tor",
                Format::pick(p, "Checking Tor…", "Check Tor"),
                dis,
                Self::probe_private_funds_tor_circuit,
                cx,
            ))
        } else {
            None
        };
        let banner = if matches!(
            posture.status_code,
            "offline_session_enforced" | "local_only_profile"
        ) {
            let title = if posture.requires_hard_teardown {
                "Money connections paused"
            } else {
                "Offline preview available"
            };
            PostureBanner::new(NoticeTone::Neutral, title)
                .body(posture.detail.clone())
                .maybe_action(action.map(IntoElement::into_any_element))
                .render(cx)
        } else {
            integration_posture_banner(
                if posture.uses_private_funds_tor {
                    PRIVATE_FUNDS_TOR_BADGE
                } else {
                    (
                        posture.short_human_status(),
                        cloak_ui_kit::PrivacyBadgeTone::Neutral,
                    )
                },
                tone,
                posture.headline.clone(),
                posture.detail.clone(),
                action,
                cx,
            )
        };
        UiSurface::col()
            .gap_1p5()
            .child(banner)
            .when(sess.private_locked(), |c| {
                c.child(UiSurface::quiet(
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
        let empty_sub: SharedString = if !st.filter_query.is_empty() {
            format!("No entries match \"{}\".", st.filter_query).into()
        } else if self.break_ui_mode(cx) != BreakUiMode::Normal {
            "Preview empty state. Leave preview for live entries.".into()
        } else if st.sync.locked
            || st.sync.offline
            || st.sync.profile == Some(SecurityProfile::LocalOnly)
        {
            "Paused while locked, offline, or in Local only.".into()
        } else if matches!(
            active_rail,
            PrivateFundsRailId::Overview | PrivateFundsRailId::PqaiEthereum
        ) {
            active_rail.spec().summary.into()
        } else if active_rail == PrivateFundsRailId::GnosisVpn {
            "Install and pin gnosis_vpn-ctl above, then start your worker to list HOPR exit nodes."
                .into()
        } else if active_rail == PrivateFundsRailId::Coinbase {
            "The last sync returned no assets.".into()
        } else if st.wallet_sidecar_ready() {
            "Sync this rail or record a review to see entries here.".into()
        } else {
            "Open a wallet in Vault & Seed or refresh status.".into()
        };
        let row_height = (f32::from(cx.theme().font_size) * 5.).max(72.);
        let list_body = VirtualList::uniform_or_empty(
            format!("private-vlist-{}", active_rail.key()),
            cx.entity(),
            (total, row_height, row_height * 4.),
            Some(&st.rail_list_scroll),
            EmptyState::new(
                format!("private-vempty-{}", active_rail.key()),
                empty_message,
                empty_sub,
            ),
            move |_, i, _, cx| {
                rail_list_row(&rows[i], i, active_rail, row_height, &weak_self, cx)
                    .into_any_element()
            },
            cx,
        );
        let filter_ctrl = (total > 5 || !st.filter_query.is_empty()).then(|| {
            let field = match st.inputs.as_ref() {
                Some(inp) => SearchInput::labeled(
                    "pf-row-filter-input",
                    &inp.filter,
                    "Filter private activity",
                    None,
                    cx,
                )
                .flex_1()
                .min_w(px(150.))
                .max_w(px(260.))
                .into_any_element(),
                None => self.edit_inputs("pf-init-filter", "Filter…", cx),
            };
            UiSurface::row_wrap()
                .child(field)
                .when(!st.filter_query.is_empty(), |r| {
                    r.child(Btn::act(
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
        UiSurface::col()
            .child(
                PageHeader::new(format!(
                    "{heading} ({})",
                    Format::plural(total, "entry", "entries")
                ))
                .compact()
                .maybe_subtitle(None)
                .maybe_right(filter_ctrl)
                .render(cx),
            )
            .child(list_body)
    }
}

fn rail_list_row(
    row: &PrivateListRow,
    idx: usize,
    rail: PrivateFundsRailId,
    row_height: f32,
    window_view: &WeakEntity<WorkspaceWindow>,
    cx: &App,
) -> Stateful<Div> {
    let details = v_flex()
        .max_w(rems(15.))
        .items_end()
        .gap_0p5()
        .child(
            UiSurface::heading_xs(row.trailing_value.clone())
                .id(format!("pf-amount-{}-{idx}", row.id))
                .max_w_full()
                .max_h(rems(2.6))
                .overflow_y_scroll()
                .text_right()
                .line_height(rems(1.2))
                .font_features(ThemeTokens::tabular_nums()),
        )
        .child(StatusPill::label(
            row.status_label.clone(),
            row.status_tone,
            cx,
        ));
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
            actions.child(Btn::act(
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
    VirtualList::row(
        format!("pf-vrow-{}-{idx}", row.id),
        row_height,
        cx.theme().border,
        Format::end_truncate(&row.primary, 36),
        Some(Format::end_truncate(&row.secondary, 58).into()),
        right,
        cx,
    )
}
