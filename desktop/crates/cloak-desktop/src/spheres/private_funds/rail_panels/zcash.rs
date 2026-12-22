//! Zcash status and available wallet actions.

use super::*;

impl RailCx<'_, '_, '_> {
    pub(super) fn panel_zcash(&mut self) -> Stateful<Div> {
        let (st, net_blk) = (self.p.state, !self.p.policy.network_allowed);
        let (bal, sync) = match self.mode() {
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
        let (pend, preview) = (&st.runtime.zcash_unknown_outcome_txs, !self.live());
        let pack = self.w.runtime_pack_status("anon_funds_zcash", self.cx);
        let ready = st.zcash_ready(pack.as_ref());
        let opened = st.runtime.zcash_unified_address.is_some();
        let existing = st.runtime.all.zcash_wallet_exists;
        let rec_dis = net_blk
            || pend.is_empty()
            || st.wallet_views.pending.is_some()
            || st.runtime.zcash_unified_address.is_none()
            || preview;
        let off = self.p.policy.requires_hard_teardown || self.p.session.locked;
        let seed_dis = !ready || preview || off;
        let label = if opened {
            "Back up…"
        } else if existing {
            "Open wallet…"
        } else {
            "Set up…"
        };
        let seed_btn = self
            .modal(
                "zcash-open-seed-recovery",
                label,
                !opened && !seed_dis,
                Modal::SeedRecovery,
            )
            .disabled(seed_dis);
        let seed_sub = if preview {
            "Leave preview to manage your wallet."
        } else if off {
            self.p.policy.detail.as_str()
        } else if !ready {
            use crate::runtime_packs::RuntimePackStatus as Pack;
            match pack {
                Some(Pack::InstalledUnverified { .. }) => "Verify the pack above to continue.",
                Some(Pack::Unpublished) => "The pack is unavailable for this build.",
                Some(s) if s.is_busy() => "Preparing Zcash…",
                _ => "Install the pack above to continue.",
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
        let rec_cb = |t: &mut WorkspaceWindow, cx: &mut Context<WorkspaceWindow>| {
            t.reconcile_private_rail_pending(Rail::Zcash, None, cx);
        };
        let status = self.status_row();
        let pack = self.pack("anon_funds_zcash", "zcash-pack");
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
            pg = pg.banner(NoticeTone::SecurityOrange, h, Some(m.into()), self.cx);
        }
        let rec_s = if net_blk {
            "Connect to Tor to check pending transactions."
        } else if !opened {
            "Reopen your wallet to check pending transactions."
        } else {
            "Check without sending again."
        };
        pg = pg
            .metrics([m1, m2], self.cx)
            .bare_section("zcash-controls", self.cx)
            .row(status)
            .row(pack)
            .sub("Zcash wallet · Testnet", seed_sub, seed_btn, self.cx);
        if !pend.is_empty() {
            pg = pg.view_action("Pending transactions", rec_s, rec_act, rec_cb, self.cx);
        }
        let b32 = |d: &str| {
            d.bytes()
                .all(|b| b"qpzry9x8gf2tvdw0s3jn54khce6mua7l".contains(&b))
        };
        let ua = (!self.w.is_any_break_ui_active(self.cx))
            .then(|| st.runtime.zcash_unified_address.as_deref().map(str::trim))
            .flatten()
            .filter(|u| (48..=512).contains(&u.len()) && u.strip_prefix("utest1").is_some_and(b32));
        pg = self.add_qr(
            pg,
            "zcash-unified-addr",
            "Orchard Unified Receive Address QR",
            ua,
        );
        if !pend.is_empty() && !self.w.is_any_break_ui_active(self.cx) {
            let tag = Format::plural(pend.len(), "txid", "txids");
            let t = "Pending Unknown-Outcome Tx Hashes";
            let body = mask_if_shielded(
                &pend.join("\n"),
                st.privacy_shield_hidden || self.p.session.locked,
            );
            pg = pg.row(self.ro("zcash-pending-txids", t, body, tag));
        }
        pg.finish(self.cx)
    }
}
