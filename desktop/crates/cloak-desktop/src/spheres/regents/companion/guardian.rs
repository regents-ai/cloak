//! Owner-approved phone backup. The companion gets the sealed vault and public addresses.
use super::*;
use cloak_core::vault::WalletRecoveryVault;
use cloak_desktop_service::domains::wallet_review::custody_bridge::ZeroizingText;
use cloak_ui_kit::InputCap;
use gpui_kit::component::{input::Input, v_flex};

use crate::spheres::shared_integration::{ApprovalArea, spawn_owner_presence_op};

impl RegentsWorkbenchView {
    pub(super) fn guardian_actions(
        &self,
        private_unlocked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.companion.data.guardian == GuardianStatus::Unknown
            || !self.companion.bridge.has_peer()
        {
            return Btn::v_ghost(
                "phone-guardian-check",
                "Connect to Check",
                |t, cx| t.refresh_companion_status(true, cx),
                cx,
            )
            .into_any_element();
        }
        if !private_unlocked {
            return Btn::act(
                "phone-guardian-unlock",
                "Open Private",
                Btn::Ghost,
                cx.listener(|t, _, w, cx| {
                    let dest = CloakDestination::PrivateFunds {
                        sub: PrivateFundsSubRoute::Overview,
                    };
                    t.shell.navigate_with_return(
                        "Mobile",
                        t.current_nav_destination(),
                        dest,
                        w,
                        cx,
                    );
                }),
            )
            .into_any_element();
        }
        let staged = self.companion.data.guardian == GuardianStatus::Staged;
        Btn::act(
            "phone-guardian-open",
            if staged {
                "Replace Backup…"
            } else {
                "Stage Backup…"
            },
            Btn::Ghost,
            cx.listener(|t, _, w, cx| {
                if !t.guardian_available(cx) || t.companion.busy.is_some() {
                    return;
                }
                t.companion.guardian_input = Some(cx.new(|cx| {
                    InputCap::capped_input(w, cx, "Recovery passphrase · 12+ characters", 512)
                        .masked(true)
                }));
                t.companion.error = None;
                cx.notify();
            }),
        )
        .into_any_element()
    }

    pub(super) fn guardian_editor(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let input = self.companion.guardian_input.as_ref()?;
        let replace = self.companion.data.guardian == GuardianStatus::Staged;
        let actions = Btn::pair(
            Btn::v_ghost(
                "phone-guardian-cancel",
                "Cancel",
                |t, cx| {
                    t.companion.dismiss_guardian();
                    cx.notify();
                },
                cx,
            ),
            Btn::view(
                "phone-guardian-stage",
                if replace { "Replace" } else { "Stage" },
                Btn::Primary,
                false,
                Self::stage_guardian,
                cx,
            ),
        );
        let scope = "Paired devices can fetch encrypted keys and public addresses for Venice, Surplus, Boundless and Arc.";
        Some(
            v_flex()
                .w_full()
                .gap_2()
                .child(Row::sub("Guardian Vault", scope, actions, cx))
                .child(Input::new(input).id("phone-guardian-passphrase").w_full())
                .into_any_element(),
        )
    }

    pub(super) fn guardian_available(&self, cx: &App) -> bool {
        self.st.active_slug == RegentsSlug::Mobile
            && self.st.is_visible
            && self.break_ui_mode(cx) == BreakUiMode::Normal
            && self.companion.available
            && !self.service.has_external_readonly_host()
            && !self.service.is_fixture_mode()
    }

    fn stage_guardian(&mut self, cx: &mut Context<Self>) {
        if self.companion.busy.is_some() || !self.guardian_available(cx) {
            return;
        }
        let Some(snap) = self.live_snapshot(cx) else {
            return;
        };
        if !request_allowed(&snap, true) || !snap.private_unlocked {
            self.companion.dismiss_guardian();
            return self.fail("Unlock Private and reconnect Phone Companion.", cx);
        }
        let pass = ZeroizingText::new(read_opt_input(&self.companion.guardian_input, cx));
        if pass.trim().chars().count() < WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH {
            return self.fail("Use at least 12 characters for recovery.", cx);
        }
        self.companion.dismiss_guardian();
        self.companion.gen_id = self.companion.gen_id.saturating_add(1);
        let request = self.companion.gen_id;
        let epoch = snap.policy_epoch;
        let started = self.companion.bridge.current_epoch();
        self.companion.error = None;
        self.companion.busy = Some("Preparing encrypted backup…");
        self.companion.task_requires_online = true;
        self.st.error_notice = None;
        self.st.status_notice = None;
        cx.notify();

        spawn_owner_presence_op(
            cx,
            &self.service,
            ApprovalArea::Private,
            "Stage an encrypted wallet backup for paired devices".into(),
            (snap.service_generation, epoch, false),
            move |t, err, _, cx| {
                if request == t.companion.gen_id {
                    t.companion.busy = None;
                    t.fail(err, cx);
                }
            },
            move |t, now, cx| {
                if request != t.companion.gen_id {
                    return false;
                }
                if !t.guardian_available(cx) || !now.is_some_and(|s| request_allowed(s, true)) {
                    t.companion.busy = None;
                    cx.notify();
                    return false;
                }
                true
            },
            move |service, presence| service.prepare_guardian_backup(&pass, &presence),
            move |t, result, current, cx| {
                if request != t.companion.gen_id {
                    return;
                }
                t.companion.busy = None;
                if !current
                    || !t.guardian_available(cx)
                    || started != t.companion.bridge.current_epoch()
                {
                    return cx.notify();
                }
                let bundle = match result {
                    Ok(b) => b,
                    Err(e) => return t.fail(e.to_string(), cx),
                };
                t.companion.data.guardian = GuardianStatus::Unknown;
                t.spawn_companion_status_cmd(
                    "Staging backup…",
                    Some(json!({"command": "vault-guardian-set", "guardianBundle": bundle})),
                    false,
                    epoch,
                    "Backup staged on this computer.",
                    cx,
                );
            },
        );
    }
}
