//! Back up a new Colony worker or direct a returning user to recovery.
use super::*;

impl WorkWorkbenchView {
    pub(super) fn sign_colony_payout(&mut self, w: &mut Window, cx: &mut Cx) {
        let wallet = read_inp(&self.local.antseed_cockpit.payout_wallet_input, cx)
            .trim()
            .to_owned();
        if wallet.is_empty() {
            self.local.antseed_cockpit.action_note = Some((
                false,
                "Enter a valid 0x Base payout wallet address first.".into(),
            ));
            return cx.notify();
        }
        self.ensure_colony_worker_then_run(
            AntseedActionRequest {
                action: "colony_link_payout".into(),
                payout_wallet: Some(wallet),
                ..Default::default()
            },
            w,
            cx,
        );
    }

    pub(super) fn prompt_colony_worker_backup(
        &mut self,
        w: &mut Window,
        cx: &mut Cx,
        follow_up: Option<AntseedActionRequest>,
    ) {
        if self.service.has_external_readonly_host() || self.service.is_fixture_mode() {
            self.local.antseed_cockpit.action_note =
                Some((false, "Wallet changes require a writable profile.".into()));
            return cx.notify();
        }
        crate::spheres::shared_integration::choose_new_wallet_backup(
            &self.service,
            &self.window_id,
            "Colony worker key",
            w,
            cx,
            move |view, backup, cx| view.provision_colony_worker(backup, follow_up.clone(), cx),
        );
    }

    pub(super) fn ensure_colony_worker_then_run(
        &mut self,
        req: AntseedActionRequest,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !self.is_visible || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        if self
            .local
            .antseed_cockpit
            .runtime
            .loaded()
            .is_some_and(|r| r.colony_worker_ready)
        {
            self.run_antseed_owner_action(req, cx);
        } else if self
            .effective_ledger(self.session.read(cx), cx)
            .settlement
            .worker_address
            .is_some()
        {
            self.open_worker_recovery(w, cx);
        } else {
            self.prompt_colony_worker_backup(w, cx, Some(req));
        }
    }

    pub(super) fn open_worker_recovery(&mut self, w: &mut Window, cx: &mut Cx) {
        self.nav_to(
            CloakDestination::Cloud {
                sub: CloudSubRoute::Overview,
            },
            w,
            cx,
        );
    }

    fn provision_colony_worker(
        &mut self,
        backup: cloak_core::credentials::NewWalletBackup,
        follow_up: Option<AntseedActionRequest>,
        cx: &mut Cx,
    ) {
        if !self.is_visible || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let generation = self.session.read(cx).service_generation;
        let svc = self.service.clone();
        self.spawn_slot(
            |c| &mut c.action_slot,
            (None, true, Some(self.session.read(cx).locked)),
            move || svc.antseed_colony_provision_worker(generation, backup),
            move |t, res, cx| {
                let live = t.session.read(cx).clone();
                match res {
                    Ok(result) => {
                        t.local.antseed_cockpit.action_note = Some((true, result.summary));
                        if let Some(req) = follow_up {
                            t.refresh_antseed_runtime_async(&live, true, false, cx);
                            t.run_antseed_owner_action(req, cx);
                        } else {
                            t.refresh_antseed_cockpit_async(&live, true, cx);
                        }
                    }
                    Err(e) => {
                        t.local.antseed_cockpit.action_note = Some((false, e));
                        t.refresh_antseed_runtime_async(&live, true, false, cx);
                    }
                }
            },
            cx,
        );
        if self.local.antseed_cockpit.action_slot.busy {
            self.local.antseed_cockpit.action_note = None;
        }
        cx.notify();
    }
}
