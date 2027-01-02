//! Ephemeral local Private words & Secret Firewall preview (`Apps -> Apps & Rules`).

use super::super::state::{AppsPostureStamp, AppsUiState, Slot};
use crate::integration_shell::wipe_secret_string;
use crate::workspace::WorkspaceWindow;
use cloak_core::privacy_shield::{PrivacyShield, PrivacyShieldPolicy, RedactionMap};
use cloak_desktop_service::domains::door_gateway::DoorGatewaySnapshot;
use cloak_ui_kit::{
    BreakUiMode, Btn, FormPageBuilder, Format, InputCap, NoticeTone, StatusPill, UiSurface,
};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;

type PolicySig = (bool, bool, bool, u64);
type Outcome = (PolicySig, NoticeTone, String, String);

struct FirewallPreview {
    words: Entity<InputState>,
    payload: Entity<InputState>,
    outcome: Option<Outcome>,
    _subs: [Subscription; 2],
}

impl FirewallPreview {
    fn clear_output(&mut self) {
        if let Some((_, _, _, body)) = &mut self.outcome {
            wipe_secret_string(body);
        }
        self.outcome = None;
    }
}

impl Drop for FirewallPreview {
    fn drop(&mut self) {
        self.clear_output();
    }
}

fn evaluate_preview(payload: &str, words: &str, sig: PolicySig) -> Outcome {
    let (block, mask, neural_on, _) = sig;
    let kinds: Vec<_> = PrivacyShield::detect_secrets(payload)
        .into_iter()
        .map(|f| f.kind)
        .collect();
    if !kinds.is_empty() {
        return if block {
            let msg = PrivacyShield::secret_blocked_message(&kinds);
            (sig, NoticeTone::LiveGreen, "Would block".into(), msg)
        } else {
            let msg = format!("Detected: {}. Secret blocking is off.", kinds.join(", "));
            (sig, NoticeTone::SecurityOrange, "Not blocked".into(), msg)
        };
    }

    let mut map = RedactionMap::new();
    let (masked, n) = if mask {
        map.mask(payload, &PrivacyShieldPolicy::parse_private_terms(words))
    } else {
        (payload.to_owned(), 0)
    };
    let (restored, rn) = map.restore_counting(&masked);
    let (tone, pill) = match (mask, n) {
        (false, _) => (NoticeTone::Neutral, "Masking off".into()),
        (true, 0) => (NoticeTone::Neutral, "0 masked".into()),
        (true, n) => (NoticeTone::LiveGreen, format!("{n} masked · {rn} restored")),
    };
    let note = Format::pick(neural_on, "\nNeural detection excluded from preview.", "");
    let body = format!("Outbound\n{masked}\n\nRestored locally\n{restored}{note}");
    (sig, tone, pill, body)
}

impl WorkspaceWindow {
    pub(super) fn add_firewall_preview(
        &self,
        b: FormPageBuilder,
        ui: &AppsUiState,
        door: &DoorGatewaySnapshot,
        (stamp, can_mut): (AppsPostureStamp, bool),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FormPageBuilder {
        if stamp.locked || !can_mut || self.break_ui_mode(cx) != BreakUiMode::Normal {
            let (sub, val) = if stamp.locked {
                ("Unlock Cloak to preview rules.", "Locked")
            } else {
                ("Preview uses the current local rules.", "Unavailable")
            };
            return b.kv("Firewall preview", sub, val, cx);
        }

        let p = &door.active_policy;
        let busy = ui.slot(Slot::Firewall).busy;
        let sig = (
            p.block_secrets,
            p.mask_entities,
            p.neural_pii_enabled,
            door.generation,
        );
        let nav = self.latest_routed_destination(cx).map_or(0, |(s, _)| s);
        let key = format!(
            "apps-fw-{}-{}-{nav}-{:?}-{:?}",
            stamp.service_generation, stamp.policy_epoch, ui.active_tab, self.active_candidate_id,
        );
        let ws = cx.weak_entity();
        let state = window.use_keyed_state(key, cx, move |w, cx| {
            let words = cx.new(|cx| InputCap::capped_input(w, cx, "Acme Labs, cedar-relay", 256));
            let payload =
                cx.new(|cx| InputCap::capped_input(w, cx, "Try a sample message…", 1_024));
            let _subs = [&words, &payload].map(|ent| {
                let ws = ws.clone();
                cx.subscribe(ent, move |s: &mut FirewallPreview, _, ev, cx| {
                    if matches!(ev, InputEvent::Change) {
                        s.clear_output();
                        let _ = ws.update(cx, |_, cx| cx.notify());
                    }
                })
            });
            FirewallPreview {
                words,
                payload,
                outcome: None,
                _subs,
            }
        });

        let (words, payload, has_out) = {
            let s = state.read(cx);
            (s.words.clone(), s.payload.clone(), s.outcome.is_some())
        };
        let (w_val, p_val) = (words.read(cx).value(), payload.read(cx).value());
        let demo = p_val.trim().is_empty() && w_val.trim().is_empty();
        let has_any = !p_val.is_empty() || !w_val.is_empty() || has_out;
        let w_sub =
            "Preview only · Use two or more characters per term and separate terms with commas.";
        let p_sub = if demo {
            "The example uses sample settings. Nothing is sent."
        } else if p_val.trim().is_empty() {
            "Preview the words above or enter a message that uses them."
        } else {
            "Uses your current rules on this device. Nothing is sent."
        };

        let (st_run, st_clr) = (state.clone(), state.clone());
        let run_btn = Btn::v_primary(
            "apps-firewall-demo-run",
            Format::pick(demo, "Run example", "Preview"),
            busy,
            move |_, cx| {
                st_run.update(cx, |s, cx| {
                    let (p, w) = (s.payload.read(cx).value(), s.words.read(cx).value());
                    s.clear_output();
                    s.outcome = Some(if p.trim().is_empty() && w.trim().is_empty() {
                        let demo = cloak_core::firewall_demo::run_secret_firewall_demo();
                        let passed =
                            demo.secret_blocked && demo.pii_roundtrip_exact && demo.bytes_sent == 0;
                        let tone = if passed {
                            NoticeTone::LiveGreen
                        } else {
                            NoticeTone::SecurityOrange
                        };
                        let body = format!("{}\n{}", demo.summary, demo.masked_pii_output);
                        (sig, tone, "Example · sample settings".to_owned(), body)
                    } else {
                        evaluate_preview(if p.trim().is_empty() { &w } else { &p }, &w, sig)
                    });
                });
                cx.notify();
            },
            cx,
        );
        let clear_btn = Btn::v_win(
            "apps-firewall-demo-clear",
            "Clear",
            Btn::Ghost,
            busy || !has_any,
            move |_, w, cx| {
                st_clr.update(cx, |s, cx| {
                    s.payload.update(cx, |i, cx| i.set_value("", w, cx));
                    s.words.update(cx, |i, cx| i.set_value("", w, cx));
                    s.clear_output();
                });
                cx.notify();
            },
            cx,
        );

        let b = b
            .input(
                "Private words",
                w_sub,
                "apps-firewall-private-words-input",
                &words,
                busy,
                cx,
            )
            .input_action(
                "Firewall preview",
                p_sub,
                "apps-firewall-preview-input",
                &payload,
                Btn::pair(clear_btn, run_btn),
                cx,
            );
        let Some((_, tone, pill, body)) = state.read(cx).outcome.as_ref().filter(|o| o.0 == sig)
        else {
            return b;
        };
        let card = UiSurface::sub(cx)
            .id("apps-firewall-demo-result")
            .gap_1()
            .child(StatusPill::label(pill.clone(), *tone, cx))
            .child(UiSurface::selectable_mono(
                "apps-fw-result",
                body.clone(),
                cx,
            ));
        b.row(UiSurface::padded(card))
    }
}
