//! In-app wallet, optional offline reports and proposal review.
mod native;
use super::*;
use cloak_core::starfish_proposal::{self, ASSETS, StarfishProposal};
use cloak_core::starfish_view::WalletView;

#[derive(Clone, Default)]
pub(super) struct WalletPanel {
    local: native::Local,
    pub(super) view: Option<Arc<WalletView>>,
    asset: usize,
    review: Option<StarfishProposal>,
}

impl WalletPanel {
    pub(super) fn reset(&mut self) {
        self.local.reset();
        *self = Self::default();
    }

    pub(super) fn discard_review(&mut self) {
        self.review = None;
    }

    pub(super) fn busy(&self) -> bool {
        self.local.busy()
    }
}

impl WorkspaceWindow {
    fn wallet_visible(&self, cx: &mut Context<Self>) -> bool {
        !self.is_any_break_ui_active(cx)
            && !self.session.read(cx).private_locked()
            && self
                .service
                .snapshot()
                .is_ok_and(|s| !s.locked && s.private_unlocked)
            && with_window_state(cx, &self.window_id, |s| {
                s.active_rail == PrivateFundsRailId::Tacit && !s.privacy_shield_hidden
            })
    }

    fn starfish_review(&self, action: &str, cx: &mut Context<Self>) {
        if !self.wallet_visible(cx) {
            return;
        }
        let clip = match action {
            "paste" | "withdraw" | "send" => cx.read_from_clipboard().and_then(|i| i.text()),
            _ => None,
        };
        self.pf_update(cx, |s| {
            let panel = &mut s.tacit.wallet;
            let mut draft = serde_json::json!({"action":action});
            if action != "emergencyExit" {
                draft["asset"] = ASSETS[panel.asset].into();
                draft["amount"] = s.amount_draft.trim().into();
            }
            let result = match action {
                "paste" => starfish_proposal::parse(clip.as_deref().unwrap_or_default()),
                _ => {
                    if matches!(action, "send" | "withdraw") {
                        draft["recipient"] = clip.as_deref().unwrap_or_default().trim().into();
                    }
                    starfish_proposal::from_arguments(&draft)
                }
            };
            panel.review = None;
            match result {
                Ok(p) => {
                    panel.review = Some(p);
                    s.error_banner = None;
                }
                Err(e) => s.set_error(e),
            }
        });
    }

    fn copy_starfish(&self, receive: bool, cx: &mut Context<Self>) {
        if !self.wallet_visible(cx) {
            return;
        }
        let text = with_window_state(cx, &self.window_id, |s| {
            let panel = &s.tacit.wallet;
            if receive {
                panel.view.as_ref().map(|v| v.address.clone())
            } else {
                panel.review.as_ref().map(StarfishProposal::canonical_json)
            }
        });
        if let Some(text) = text {
            state::copy_owned_secret_to_clipboard(cx, &self.window_id, &self.service, &text);
            self.pf_update(cx, |s| s.set_status("Copied for 30 seconds. Nothing sent."));
        }
    }

    pub(super) fn starfish_setup_rows(
        &self,
        st: &PrivateFundsUiState,
        busy: bool,
        blocked: bool,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, bool) {
        let panel = &st.tacit.wallet;
        let hidden = st.privacy_shield_hidden || self.session.read(cx).private_locked();
        let mut rows = Vec::new();
        if hidden {
            return (rows, false);
        }
        let busy = busy || self.session.read(cx).apps_paused;
        let in_setup = self.native_rows(&mut rows, panel, busy, blocked, cx);
        (rows, in_setup)
    }

    pub(super) fn starfish_tx_rows(
        &self,
        st: &PrivateFundsUiState,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let panel = &st.tacit.wallet;
        let hidden = st.privacy_shield_hidden || self.session.read(cx).private_locked();
        let mut rows = Vec::new();
        if hidden {
            return rows;
        }
        let busy = busy || self.session.read(cx).apps_paused;
        if let Some(v) = &panel.view {
            let copy = Btn::view(
                "starfish-receive",
                "Copy address",
                Btn::Ghost,
                busy,
                |w: &mut WorkspaceWindow, cx| w.copy_starfish(true, cx),
                cx,
            );
            let close = self.state_button(
                "starfish-close",
                "Close",
                busy,
                |s| s.tacit.wallet = WalletPanel::default(),
                cx,
            );
            rows.push(Row::sub(
                Format::pick(
                    panel.local.local_view,
                    "My receive address",
                    "Imported · Unverified",
                ),
                format!("{}\n{}", v.fingerprint, v.summary),
                UiSurface::bar().child(copy).child(close),
                cx,
            ));
        }
        let review = |id, label, action, cx: &mut Context<Self>| {
            Btn::view(
                id,
                label,
                Btn::Ghost,
                busy,
                move |w: &mut WorkspaceWindow, cx| w.starfish_review(action, cx),
                cx,
            )
        };
        let asset = self.state_button(
            "starfish-asset",
            format!("{} ›", ASSETS[panel.asset]),
            busy,
            |s| {
                let p = &mut s.tacit.wallet;
                p.asset = (p.asset + 1) % ASSETS.len();
                p.review = None;
            },
            cx,
        );
        rows.push(Row::sub(
            "Prepare a transaction",
            "Deposit tokens or send and withdraw pool shares. Copy the destination first for Send or Withdraw.",
            UiSurface::bar().child(asset).child(review(
                "starfish-paste",
                "Paste proposal",
                "paste",
                cx,
            )),
            cx,
        ));
        rows.push(Row::field_strip([match &st.inputs {
            Some(i) => {
                UiSurface::flex_input("starfish-amount", 200., &i.amount, false).into_any_element()
            }
            None => self.edit_inputs("starfish-edit", "Enter amount…", cx),
        }]));
        rows.push(Row::sub(
            "Review only",
            "Send takes a full tacit2 address. Withdraw takes an Ethereum address.",
            UiSurface::bar()
                .child(review("starfish-deposit", "Deposit", "deposit", cx))
                .child(review("starfish-send", "Send", "send", cx))
                .child(review("starfish-withdraw", "Withdraw", "withdraw", cx)),
            cx,
        ));
        rows.push(Row::sub(
            "Emergency recovery",
            "A frozen chain requires a commitment and binding before exiting all unspent notes.",
            review("starfish-exodus", "Review exit", "emergencyExit", cx),
            cx,
        ));
        if let Some(p) = &panel.review {
            let copy = Btn::view(
                "starfish-copy-review",
                "Copy JSON",
                Btn::Ghost,
                busy,
                |w: &mut WorkspaceWindow, cx| w.copy_starfish(false, cx),
                cx,
            );
            let clear = self.state_button(
                "starfish-dismiss",
                "Dismiss",
                busy,
                |s| s.tacit.wallet.review = None,
                cx,
            );
            rows.push(Row::sub(
                "Selected proposal · Unsigned",
                p.review_text(),
                UiSurface::bar().child(copy).child(clear),
                cx,
            ));
            rows.push(self.prepare_row(panel, p, busy, cx));
        }
        if !panel.local.local_view {
            rows.push(Row::sub(
                "Offline reports",
                "Optional. Imported addresses and balances cannot authorize a payment.",
                tacit_btn(
                    "starfish-open-wallet",
                    "Open report…",
                    Btn::Ghost,
                    busy,
                    Job::Wallet,
                    cx,
                ),
                cx,
            ));
        }
        rows
    }
}

pub(super) fn save_history(
    path: &Path,
    bytes: &[u8],
    current: impl FnOnce() -> bool,
) -> std::io::Result<()> {
    use cloak_core::storage::{reject_symlink_path, set_owner_only_file_permissions};
    use std::io::Write;
    reject_symlink_path(path)?;
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    set_owner_only_file_permissions(file.path())?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    if !current() {
        return Err(std::io::ErrorKind::Interrupted.into());
    }
    file.persist_noclobber(path)?;
    Ok(())
}
