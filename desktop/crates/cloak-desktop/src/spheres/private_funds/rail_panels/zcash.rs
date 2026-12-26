//! Pure Zcash status and wallet-action panel UI (controller actions live on `RailCx`).

use super::super::models::mask_if_shielded;
use super::super::state::{PrivateFundsUiState as PfState, WalletRead};
use super::{metric, reading};
use crate::runtime_packs::RuntimePackStatus as Pack;
use crate::spheres::shared_integration::readout_row;
use cloak_desktop_service::domains::wallet_review::private_funds_policy::format_zatoshis_exact;
use cloak_ui_kit::{BreakUiMode, Btn, FormPageBuilder, Format, NoticeTone};
use gpui_kit::component::button::Button;
use gpui_kit::{AnyElement, Context, Div, Stateful};

pub(super) struct ZcashSlots {
    pub status: AnyElement,
    pub pack: AnyElement,
    pub seed_btn: Button,
    pub qr: Option<AnyElement>,
}

pub(super) fn valid_unified_address(st: &PfState, in_break: bool) -> Option<&str> {
    let b32 = |d: &str| {
        d.bytes()
            .all(|b| b"qpzry9x8gf2tvdw0s3jn54khce6mua7l".contains(&b))
    };
    (!in_break)
        .then(|| st.runtime.zcash_unified_address.as_deref().map(str::trim))
        .flatten()
        .filter(|u| (48..=512).contains(&u.len()) && u.strip_prefix("utest1").is_some_and(b32))
}

pub(super) fn seed_cta_spec(
    st: &PfState,
    pack: Option<&Pack>,
    preview: bool,
    off: bool,
) -> (&'static str, bool, bool) {
    let ready = st.zcash_ready(pack);
    let opened = st.runtime.zcash_unified_address.is_some();
    let existing = st.runtime.all.zcash_wallet_exists;
    let seed_dis = !ready || preview || off;
    let label = if opened {
        "Back up…"
    } else if existing {
        "Open wallet…"
    } else {
        "Set up…"
    };
    (label, !opened && !seed_dis, seed_dis)
}

pub(super) fn render_panel<V: 'static>(
    (st, policy_detail, pack_status): (&PfState, &str, Option<&Pack>),
    (mode, live, in_break): (BreakUiMode, bool, bool),
    (net_blk, off, locked): (bool, bool, bool),
    slots: ZcashSlots,
    on_reconcile: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let (bal, sync) = match mode {
        BreakUiMode::WorstCase => (
            format_zatoshis_exact(2_100_000_000_000_000),
            "3,184,220 / 3,184,500 (99%)".into(),
        ),
        BreakUiMode::One => (format_zatoshis_exact(100_000_000), "1 / 1 (100%)".into()),
        BreakUiMode::Empty => ("—".into(), "—".into()),
        _ if st.runtime.zcash_unified_address.is_none() => ("—".into(), "Not connected".into()),
        _ if st.runtime.zcash_tip_height == 0
            || st.runtime.zcash_synced_height != st.runtime.zcash_tip_height =>
        {
            ("— (awaiting sync)".into(), "Awaiting sync".into())
        }
        _ => (
            format_zatoshis_exact(st.runtime.zcash_spendable_zatoshis),
            format!(
                "{} / {} (100%)",
                st.runtime.zcash_synced_height, st.runtime.zcash_tip_height
            ),
        ),
    };
    let (pend, preview) = (&st.runtime.zcash_unknown_outcome_txs, !live);
    let ready = st.zcash_ready(pack_status);
    let opened = st.runtime.zcash_unified_address.is_some();
    let existing = st.runtime.all.zcash_wallet_exists;
    let rec_dis = net_blk
        || pend.is_empty()
        || st.wallet_views.pending.is_some()
        || st.runtime.zcash_unified_address.is_none()
        || preview;
    let seed_sub = if preview {
        "Leave preview to manage your wallet."
    } else if off {
        policy_detail
    } else if !ready {
        match pack_status {
            None | Some(Pack::Refreshing(_)) => "Checking Zcash…",
            Some(Pack::InstalledUnverified { .. }) => "Choose Verify Disk to continue.",
            Some(s) if s.unpublished() => "Zcash is unavailable in this build.",
            Some(s) if s.is_busy() => "Preparing Zcash…",
            _ => "Set up the Zcash pack above to continue.",
        }
    } else if opened {
        "Save an encrypted backup."
    } else if existing {
        "Use your 24 words to reopen this wallet."
    } else {
        "Create a wallet or restore one with 24 words."
    };
    let rec_lbl = Format::pick(
        reading(st, WalletRead::Reconcile),
        "Checking…",
        "Check status",
    );
    let rec_act = ("zcash-reconcile-pending", rec_lbl, Btn::Primary, rec_dis);
    let bal_m = mask_if_shielded(&bal, st.privacy_shield_hidden);
    let m1 = metric(
        "Orchard Spendable",
        bal_m,
        "Exact zatoshis · zero transparent t-addresses",
    );
    let m2 = metric("Sync height", sync, "Testnet · Tor");
    let mut pg = FormPageBuilder::new("zcash-panel").gap(12.);
    if !pend.is_empty() {
        let n = Format::plural(pend.len(), "pending tx", "pending txs");
        let m = format!("{n}: reconcile before sending again to prevent double-spends.");
        let h = "Post-Broadcast Reconciliation Required";
        pg = pg.banner(NoticeTone::SecurityOrange, h, Some(m.into()), cx);
    }
    let rec_s = if net_blk {
        "Connect to Tor to check pending transactions."
    } else if !opened {
        "Reopen your wallet to check pending transactions."
    } else {
        "Check without sending again."
    };
    pg = pg
        .metrics([m1, m2], cx)
        .bare_section("zcash-controls", cx)
        .row(slots.status)
        .row(slots.pack)
        .sub("Zcash wallet · Testnet", seed_sub, slots.seed_btn, cx);
    if !pend.is_empty() {
        pg = pg.view_action("Pending transactions", rec_s, rec_act, on_reconcile, cx);
    }
    if let Some(qr) = slots.qr {
        pg = pg.row(qr);
    }
    if !pend.is_empty() && !in_break {
        let tag = Format::plural(pend.len(), "txid", "txids");
        let t = "Pending Unknown-Outcome Tx Hashes";
        let body = mask_if_shielded(&pend.join("\n"), st.privacy_shield_hidden || locked);
        pg = pg.row(readout_row("zcash-pending-txids", t, body, tag, cx));
    }
    pg.finish(cx)
}
