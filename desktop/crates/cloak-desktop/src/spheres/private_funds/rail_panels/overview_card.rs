//! Account and private money galleries, with shared status and actions.

use super::super::rail_value_card;
use super::super::shell::{private_rail_mark, private_rail_pin_key};
use super::{
    AppSession, DesktopService, PfState, Rail, RailConnectionState, RailCx, SecurityProfile,
    mask_if_shielded, pick, rail_website,
};
use crate::{WorkspaceWindow, state::gallery};
use cloak_ui_kit::{BreakUiMode, CatalogWorkbench, LucideIcon, NoticeTone, StatusPill, UiSurface};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use std::collections::BTreeSet;

const OVERVIEW_CARD_GRID: (f32, f32, f32) = (300., 620., 12.);
const OVERVIEW_IDS: [&str; 4] = [
    "private-rail-filter",
    "private-overview-rails",
    "private-rail-empty",
    "private-rail-clear",
];
const OVERVIEW_COPY: [&str; 4] = [
    "Filter accounts",
    "Clear filter",
    "No matching accounts",
    "Try a name, network, or status.",
];

impl RailCx<'_, '_, '_> {
    pub(super) fn money_gallery(&mut self, private: bool) -> CatalogWorkbench {
        let (st, sess, mode) = (self.p.state, self.p.session, self.mode());
        let pins = self.w.command_wheel_state(self.cx).pinned_sphere_apps;
        let mut rails: Vec<_> = Rail::RAILS_ONLY
            .iter()
            .copied()
            .filter(|&rail| super::super::is_account(rail) != private)
            .collect();
        rails.sort_by_key(|&r| {
            (
                private_rail_pin_key(r, &pins).is_none(),
                r != Rail::Coinbase,
            )
        });
        let svc = &self.w.service;
        let cards = rails
            .into_iter()
            .map(|r| {
                let weak = self.cx.weak_entity();
                render_card(
                    r,
                    &pins,
                    (st, sess, mode),
                    svc,
                    (
                        move |t: &mut WorkspaceWindow, w, cx| t.open_rail(r, w, cx),
                        move |key, cx| {
                            let _ = weak.update(cx, |ws, cx| ws.toggle_sphere_pin(key, cx));
                        },
                        |url, t: &mut WorkspaceWindow, w, cx| t.review_rail_website(url, w, cx),
                    ),
                    self.cx,
                )
            })
            .collect();
        let (ids, copy) = if private {
            (
                [
                    "shield-filter",
                    "shield-gallery",
                    "shield-empty",
                    "shield-clear",
                ],
                [
                    "Filter private money",
                    "Clear filter",
                    "No matching protocols",
                    "Try a name, network or status.",
                ],
            )
        } else {
            (OVERVIEW_IDS, OVERVIEW_COPY)
        };
        CatalogWorkbench::new(
            ids,
            copy,
            sess.service_generation,
            OVERVIEW_CARD_GRID,
            cards,
        )
    }
}
const OVERVIEW_LOGO_PX: f32 = 55.;

pub(super) const fn rail_pack_unavailable(rail: Rail) -> bool {
    #[cfg(feature = "pack-private-crypto")]
    {
        let _ = rail;
        false
    }
    #[cfg(not(feature = "pack-private-crypto"))]
    {
        matches!(
            rail,
            Rail::Tacit | Rail::Seal | Rail::Aztec | Rail::Zama | Rail::Monerium
        )
    }
}

const fn overview_network_tag(rail: Rail) -> &'static str {
    match rail {
        Rail::PrivacyPoolsV2 => "Over Tor · Base & ETH",
        Rail::Railgun => "Over Tor · Multi-chain",
        Rail::Zcash => "Testnet preview · Tor",
        Rail::PqaiEthereum => "Devnet preview · Offline",
        Rail::Tacit => "Tor · STARFISH V2",
        Rail::Seal => "Sepolia preview · Tor",
        Rail::Aztec => "Testnet preview · Tor",
        Rail::Zama => "Sepolia preview · Normal Web",
        Rail::Monerium => "Sandbox · SEPA IBAN",
        Rail::GnosisVpn => "HOPR mixnet · Normal Web",
        Rail::Coinbase => "Device Login · Normal Web",
        Rail::NativeSignerDefi => "Safe v1.4.1 · USB & DeFi",
        Rail::Overview => "",
    }
}

fn overview_rail_status(
    rail: Rail,
    st: &PfState,
    sess: &AppSession,
    mode: BreakUiMode,
    service: &DesktopService,
) -> (&'static str, NoticeTone, String, Option<String>) {
    let spec = rail.spec();
    let p = service.evaluate_rail_posture(rail, false, false, false);
    if sess.private_locked() || p.status_code == "surface_locked" {
        return ("Locked", NoticeTone::SecurityOrange, p.detail, None);
    }
    if sess.offline_session_enforced || p.status_code == "offline_session_enforced" {
        return ("Offline", NoticeTone::SecurityOrange, p.detail, None);
    }
    if sess.security_profile == SecurityProfile::LocalOnly || p.status_code == "local_only_profile"
    {
        let lbl = pick(rail == Rail::PqaiEthereum, "Devnet preview", "Local only");
        return (lbl, NoticeTone::Neutral, p.detail, None);
    }
    if rail_pack_unavailable(rail) {
        return (
            "Optional pack",
            NoticeTone::Neutral,
            format!(
                "{} requires the optional private-crypto pack.",
                spec.short_label
            ),
            None,
        );
    }
    if !p.network_allowed {
        let (badge, tone) = match p.status_code.as_bytes() {
            b"offline_devnet_preview" => ("Devnet preview", NoticeTone::InfoBlue),
            b"private_funds_tor_required" => ("Tor required", NoticeTone::SecurityOrange),
            b"all_modes_required" => ("Normal Web", NoticeTone::SecurityOrange),
            _ => (p.short_human_status(), NoticeTone::Neutral),
        };
        return (badge, tone, p.detail, None);
    }
    let hidden = st.privacy_shield_hidden || sess.private_locked();
    let live_mode = mode == BreakUiMode::Normal;
    let bal_of = |sum: Option<&str>| {
        live_mode
            .then(|| sum.map(|b| mask_if_shielded(b, hidden)))
            .flatten()
    };
    match st.rail_runtime_status(rail) {
        Some(rt) => {
            use RailConnectionState as C;
            match rt.connection {
                C::ConnectedSynced => (
                    pick(
                        spec.mainnet_compile_locked,
                        "Connected · Preview",
                        "Connected",
                    ),
                    NoticeTone::LiveGreen,
                    rt.detail.clone(),
                    bal_of(rt.balance_summary.as_deref()),
                ),
                C::ConnectedAwaitingSync => (
                    "Syncing",
                    NoticeTone::InfoBlue,
                    rt.detail.clone(),
                    bal_of(rt.balance_summary.as_deref()),
                ),
                C::StagedDisconnected => ("Standby", NoticeTone::InfoBlue, rt.detail.clone(), None),
                C::NotConnected => (
                    "Not connected",
                    NoticeTone::SecurityOrange,
                    rt.detail.clone(),
                    None,
                ),
            }
        }
        None if st.runtime.status_gen.is_some() => (
            "Checking…",
            NoticeTone::InfoBlue,
            "Checking wallet and rail status.".into(),
            None,
        ),
        None => (
            "Not connected",
            NoticeTone::Neutral,
            spec.summary.to_owned(),
            None,
        ),
    }
}

pub(super) fn render_card<V: 'static>(
    rail: Rail,
    pins: &BTreeSet<String>,
    (st, sess, mode): (&PfState, &AppSession, BreakUiMode),
    service: &DesktopService,
    (on_open, on_toggle_pin, on_review_site): (
        impl Fn(&mut V, &mut Window, &mut Context<V>) + Copy + 'static,
        impl Fn(String, &mut App) + 'static,
        impl Fn(&'static str, &mut V, &mut Window, &mut Context<V>) + 'static,
    ),
    cx: &mut Context<V>,
) -> (String, Stateful<Div>) {
    let spec = rail.spec();
    let key = private_rail_pin_key(rail, pins)
        .cloned()
        .unwrap_or_else(|| format!("private.{}", rail.key()));
    let base = UiSurface::card(format!("private-card-{}", rail.key()), cx)
        .min_h(px(148.))
        .p(px(14.))
        .gap(px(10.))
        .hover(|el| {
            el.bg(cx.theme().muted)
                .border_color(cx.theme().primary.opacity(0.35))
        });
    let open = (format!("overview-open-{}", rail.key()), "Open");
    let (card, actions) = gallery::card(
        base,
        on_toggle_pin,
        (pins, key),
        spec.short_label,
        open,
        cx,
        on_open,
    );
    let site = rail_website(rail).map(|url| {
        let sid = format!("private-website-{}", rail.key());
        let tip = format!("Review {} website", spec.short_label);
        let cb = cx.listener(move |t, _, w, cx| {
            cx.stop_propagation();
            on_review_site(url, t, w, cx);
        });
        gallery::icon(sid, tip, LucideIcon::ArrowUpRight).on_click(cb)
    });
    let (badge, tone, detail, balance) = overview_rail_status(rail, st, sess, mode, service);
    let net_tag = overview_network_tag(rail);
    let meta = UiSurface::row_wrap()
        .gap_x(px(6.))
        .gap_y(px(2.))
        .child(StatusPill::label(badge, tone, cx))
        .child(UiSurface::quiet(net_tag, cx));
    let ttl = v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(4.))
        .pr(px(14.))
        .child(UiSurface::heading_sm(spec.short_label).truncate())
        .child(meta)
        .children(balance.map(|bal| {
            div()
                .text_xs()
                .font_medium()
                .text_color(cx.theme().foreground)
                .truncate()
                .child(bal)
        }));
    let mark = private_rail_mark(rail, OVERVIEW_LOGO_PX, cx);
    let head = h_flex()
        .items_start()
        .gap(px(12.))
        .min_w_0()
        .child(mark)
        .child(ttl);
    let tile = card
        .child(head)
        .child(UiSurface::quiet(spec.summary, cx))
        .child(
            actions
                .mt_auto()
                .justify_end()
                .children(site)
                .children(rail_value_card(rail).map(|card| card.info_button())),
        )
        .aria_description(detail)
        .tooltip(UiSurface::hint(format!("Open {}", spec.short_label)));
    let preview = pick(spec.mainnet_compile_locked, "preview", "");
    let hay = format!(
        "{} {} {} {} {net_tag} {badge} {preview}",
        spec.title, spec.short_label, spec.summary, spec.network_label
    );
    (hay, tile)
}
