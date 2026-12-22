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
        let zc_pack = crate::runtime_packs::RuntimePacksGlobal::sync_and_snapshot(
            &self.w.window_id,
            &self.w.service.data_dir(),
            crate::runtime_packs::PackPolicy::from_session(self.p.session),
            self.cx,
        )
        .statuses
        .remove("anon_funds_zcash");
        let zc_unverified = matches!(
            zc_pack,
            Some(crate::runtime_packs::RuntimePackStatus::InstalledUnverified { .. })
        );
        let ready = st.runtime.zcash_pack_installed
            || matches!(
                zc_pack,
                Some(crate::runtime_packs::RuntimePackStatus::InstalledVerified { .. })
            )
            || preview;
        let rec_dis = net_blk
            || pend.is_empty()
            || st.wallet_views.pending.is_some()
            || st.runtime.zcash_unified_address.is_none()
            || preview;
        let off = self.p.policy.requires_hard_teardown || self.p.session.locked;
        let seed_dis = !ready || preview || off;
        let seed_lbl = if ready {
            "Create / Restore 24-Word Seed…"
        } else if zc_unverified {
            "Verify Zcash Pack First"
        } else {
            "Install Zcash Pack First"
        };
        let seed_btn = self
            .modal(
                "zcash-open-seed-recovery",
                seed_lbl,
                st.runtime.zcash_unified_address.is_none() && !seed_dis,
                Modal::SeedRecovery,
            )
            .disabled(seed_dis);
        let s_ok = "Create, restore, or export encrypted 0600 Zcash backup behind fresh OS Owner Presence.";
        let s_no = if zc_unverified {
            "Zcash pack files are on disk but unverified. Click Verify above before creating or restoring a seed."
        } else {
            "Install the SHA-256-verified Zcash runtime pack above before creating or restoring a seed."
        };
        let seed_sub = if preview {
            "Preview only. Leave preview to manage a Zcash wallet."
        } else if off {
            self.p.policy.detail.as_str()
        } else {
            pick(ready, s_ok, s_no)
        };
        let rec_lbl = pick(
            reading(st, WalletRead::Reconcile),
            "Checking…",
            "Reconcile Pending",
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
        let m2 = metric("Sync Height", sync, "Pinned cloak-zcash-wallet over Tor");
        let mut pg = FormPageBuilder::new("zcash-panel").gap(12.);
        if !pend.is_empty() {
            let n = Format::plural(pend.len(), "pending tx", "pending txs");
            let m = format!("{n}: reconcile before sending again to prevent double-spends.");
            let h = "Post-Broadcast Reconciliation Required";
            pg = pg.banner(NoticeTone::SecurityOrange, h, Some(m.into()), self.cx);
        }
        let seed_t = "Isolated 24-Word Zcash Orchard Seed & Recovery";
        let rec_s = "Unconditional teardown on Tor loss, Local only, or Offline.";
        pg = pg
            .metrics([m1, m2], self.cx)
            .bare_section("zcash-controls", self.cx)
            .row(status)
            .row(pack)
            .sub(seed_t, seed_sub, seed_btn, self.cx)
            .view_action("Note Recovery & Reconcile", rec_s, rec_act, rec_cb, self.cx);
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
