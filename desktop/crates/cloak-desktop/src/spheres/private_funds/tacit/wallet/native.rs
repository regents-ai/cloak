//! Session-scoped controls for the in-process wallet. Only public history and
//! the current readout live in window state. No signer or agent bridge here.
use super::*;
use cloak_desktop_service::domains::wallet_review::starfish_wallet::{
    Action, Checkpoint, EvmChoice, Outcome, Review, Secret,
};
use cloak_ui_kit::InputCap;
use gpui_kit::component::input::InputState;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Create,
    Backup,
    Restore,
    Import,
}

#[derive(Clone)]
struct Setup {
    mode: Mode,
    first: Entity<InputState>,
    repeat: Option<Entity<InputState>>,
}

struct Running {
    id: String,
    label: &'static str,
    network: bool,
    stopped: AtomicBool,
}

#[derive(Clone, Default)]
pub(super) struct Local {
    exists: Option<bool>,
    attempted: bool,
    accounts: Option<(Arc<[EvmChoice]>, usize)>,
    setup: Option<Setup>,
    run: Option<Arc<Running>>,
    pub(super) local_view: bool,
    history: Option<Arc<Checkpoint>>,
    quote: Option<Arc<Review>>,
}

impl Local {
    fn stop(&self) {
        if let Some(job) = &self.run {
            job.stopped.store(true, Ordering::Release);
            if job.network {
                cancel_live_request(&job.id);
            }
        }
    }

    pub(super) fn reset(&mut self) {
        self.stop();
        *self = Self::default();
    }

    pub(super) fn busy(&self) -> bool {
        self.run.is_some()
    }
}

impl WalletPanel {
    pub(in super::super) fn cancel_scan(&mut self) {
        if self.local.run.as_ref().is_some_and(|job| job.network) {
            self.reset();
        }
    }
}

enum JobKind {
    Check,
    ListEvm,
    UseEvm(EvmChoice),
    Setup(Mode, Secret, Secret),
    Receive,
    Scan,
    Quote(Arc<Checkpoint>, StarfishProposal, String),
    Export(Arc<Review>),
}

impl WorkspaceWindow {
    fn starfish_unavailable(&self, cx: &Context<Self>) -> Option<&'static str> {
        let session = self.session.read(cx);
        if session.offline_session_enforced
            || session.security_profile == SecurityProfile::LocalOnly
        {
            Some("Starfish wallet is unavailable in Offline or Local Only mode.")
        } else if session.apps_paused {
            Some("Resume Apps to use this wallet.")
        } else {
            None
        }
    }

    fn native_job(&self, kind: JobKind, cx: &mut Context<Self>) {
        let scan = matches!(kind, JobKind::Scan);
        if self.starfish_unavailable(cx).is_some()
            || !self.wallet_visible(cx)
            || (scan && !self.session.read(cx).tor_available)
        {
            return;
        }
        let label = match &kind {
            JobKind::Check => "Checking this profile…",
            JobKind::ListEvm => "Checking your Ethereum accounts…",
            JobKind::UseEvm(_) => "Waiting for approval to sign the Tacit v2 wallet message…",
            JobKind::Setup(..) => "Checking owner and wallet backup…",
            JobKind::Scan => "Checking public history over Tor and scanning your notes…",
            JobKind::Receive => "Opening your receive address…",
            JobKind::Quote(..) => "Checking balances and preparing your review…",
            JobKind::Export(_) => "Waiting for approval and preparing the private export…",
        };
        let pending = with_window_state(cx, &self.window_id, |s| {
            let panel = &mut s.tacit.wallet;
            if panel.local.run.is_some() {
                return None;
            }
            if let JobKind::UseEvm(choice) = &kind {
                let (choices, index) = panel.local.accounts.as_ref()?;
                if !choice.same_selection(choices.get(*index)?) {
                    return None;
                }
            }
            panel.local.attempted = true;
            panel.local.quote = None;
            panel.local.accounts = None;
            if scan {
                panel.local.history = None;
                panel.view = None;
                panel.local.local_view = false;
            }
            let job = Arc::new(Running {
                id: uuid::Uuid::new_v4().to_string(),
                label,
                network: scan,
                stopped: AtomicBool::new(false),
            });
            let weak = Arc::downgrade(&job);
            panel.local.run = Some(job);
            s.error_banner = None;
            s.status_banner = None;
            Some((weak, s.wallet_read_scope()))
        });
        let Some((ticket, (ui, generation, epoch))) = pending else {
            return;
        };
        cx.notify();
        let service = self.service.clone();
        let opening = match &kind {
            JobKind::Setup(Mode::Restore, ..) => Some("Open encrypted Starfish backup"),
            JobKind::Quote(_, p, _) if p.action == "emergencyExit" => {
                Some("Open recovery evidence")
            }
            _ => None,
        };
        let picker = opening.map(|label| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(label.into()),
            })
        });
        let saving = match &kind {
            JobKind::Setup(Mode::Create | Mode::Backup, ..) => Some("wallet.cloakstar"),
            JobKind::Export(_) => Some("starfish-private.json"),
            _ => None,
        };
        let destination =
            saving.map(|name| cx.prompt_for_new_path(&service.data_dir(), Some(name)));
        let token = ticket.clone();
        let work = async move {
            let path = if let Some(open) = picker {
                let Ok(Ok(Some(mut files))) = open.await else {
                    return Ok(None);
                };
                files.pop()
            } else if let Some(save) = destination {
                let Ok(Ok(Some(path))) = save.await else {
                    return Ok(None);
                };
                Some(path)
            } else {
                None
            };
            let Some(run) = token.upgrade() else {
                return Ok(None);
            };
            let action = match kind {
                JobKind::Check => Action::Check,
                JobKind::ListEvm => Action::ListEvm,
                JobKind::UseEvm(choice) => Action::UseEvm(choice),
                JobKind::Receive => Action::Receive,
                JobKind::Scan => Action::Scan(run.id.clone()),
                JobKind::Quote(source, proposal, address) => {
                    Action::Quote(source, proposal, address, path)
                }
                JobKind::Export(quote) => Action::Approve(quote, path.ok_or("Choose a new file.")?),
                JobKind::Setup(Mode::Create, a, b) => {
                    Action::Create(a, b, path.ok_or("Choose a backup file.")?)
                }
                JobKind::Setup(Mode::Backup, a, b) => {
                    Action::Backup(a, b, path.ok_or("Choose a backup file.")?)
                }
                JobKind::Setup(Mode::Restore, pass, _) => {
                    Action::Restore(pass, path.ok_or("Choose a backup.")?)
                }
                JobKind::Setup(Mode::Import, root, _) => Action::Import(root),
            };
            drop(run);
            service
                .starfish_wallet(action, (generation, epoch), || {
                    token
                        .upgrade()
                        .is_some_and(|j| !j.stopped.load(Ordering::Acquire))
                })
                .map(Some)
        };
        cx.spawn(async move |weak, cx| {
            let result = cx.background_executor().spawn(work).await;
            let _ = weak.update(cx, |w, cx| {
                let stale = !w.service.snapshot().is_ok_and(|s| {
                    ApprovalArea::Private.matches(&s, generation, epoch, scan) && !s.apps_paused
                });
                w.pf_update(cx, |s| {
                    let p = &mut s.tacit.wallet;
                    let Some(job) = p.local.run.take_if(|r| ticket.ptr_eq(&Arc::downgrade(r))) else {
                        return;
                    };
                    if stale || s.ui_generation != ui || s.privacy_shield_hidden
                        || s.active_rail != PrivateFundsRailId::Tacit {
                        *p = WalletPanel::default();
                        return;
                    }
                    if job.stopped.load(Ordering::Acquire) && !matches!(result, Ok(Some(Outcome::Saved))) {
                        *p = WalletPanel::default();
                        p.local.attempted = true;
                        s.set_status("Stopped. Check saved files and reserved notes before retrying.");
                        return;
                    }
                    match result {
                        Ok(Some(Outcome::Configured(exists))) => p.local.exists = Some(exists),
                        Ok(Some(Outcome::Accounts(accounts))) => {
                            p.local.accounts = Some((accounts.into(), 0));
                        }
                        Ok(Some(Outcome::Open(view, checkpoint))) => {
                            p.local.exists = Some(true);
                            p.local.local_view = true;
                            p.local.history = checkpoint;
                            p.view = Some(Arc::new(view));
                        }
                        Ok(Some(Outcome::Review(approval))) => p.local.quote = Some(approval),
                        Ok(Some(Outcome::Status(message))) => s.set_status(message),
                        Ok(Some(Outcome::Saved)) => {
                            p.review = None;
                            p.local.history = None;
                            p.view = None;
                            s.set_status("Saved privately. Nothing sent. Check settlement before preparing another payment.");
                        }
                        Ok(None) => {}
                        Err(e) => s.set_error(e),
                    }
                });
            });
        }).detach();
    }

    fn setup_starfish(&self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if !self.wallet_visible(cx) {
            return;
        }
        let label = match mode {
            Mode::Import => "Tacit V2 root · 64 hex characters",
            _ => "Backup passphrase · at least 12 characters",
        };
        let first = cx.new(|cx| InputCap::capped_input(window, cx, label, 256).masked(true));
        let repeat = matches!(mode, Mode::Create | Mode::Backup).then(|| {
            cx.new(|cx| InputCap::capped_input(window, cx, "Repeat passphrase", 256).masked(true))
        });
        self.pf_update(cx, |s| {
            s.tacit.wallet.local.setup = Some(Setup {
                mode,
                first,
                repeat,
            });
        });
    }

    fn finish_starfish_setup(&self, accept: bool, w: &mut Window, cx: &mut Context<Self>) {
        let form = with_window_state(cx, &self.window_id, |s| s.tacit.wallet.local.setup.take());
        let Some(form) = form else { return };
        let mut take = |field: Entity<InputState>| {
            let value = Secret::new(field.read(cx).value().to_string());
            field.update(cx, |i, cx| i.set_value(String::new(), w, cx));
            value
        };
        let first = take(form.first);
        let repeat = form.repeat.map(take).unwrap_or_default();
        cx.notify();
        if accept {
            self.native_job(JobKind::Setup(form.mode, first, repeat), cx);
        }
    }

    /// Return true when a modal operation owns the wallet rows.
    pub(super) fn native_rows(
        &self,
        rows: &mut Vec<AnyElement>,
        panel: &WalletPanel,
        busy: bool,
        blocked: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let local = &panel.local;
        if let Some(reason) = self.starfish_unavailable(cx) {
            rows.push(Row::sub("Starfish wallet", reason, UiSurface::bar(), cx));
            return true;
        }
        let disabled = busy;
        if let Some(job) = &local.run {
            let stopping = job.stopped.load(Ordering::Acquire);
            rows.push(Row::sub(
                "Starfish wallet",
                if stopping { "Stopping…" } else { job.label },
                self.state_button(
                    "native-stop",
                    "Cancel",
                    stopping,
                    |s| s.tacit.wallet.local.stop(),
                    cx,
                ),
                cx,
            ));
            return true;
        }
        if let Some(review) = &local.quote {
            let approval = review.clone();
            let approve = Btn::view(
                "native-approve",
                "Approve and save…",
                Btn::Primary,
                disabled,
                move |w: &mut WorkspaceWindow, cx| {
                    w.native_job(JobKind::Export(approval.clone()), cx)
                },
                cx,
            );
            let back = self.state_button(
                "native-back",
                "Cancel",
                false,
                |s| s.tacit.wallet.local.quote = None,
                cx,
            );
            rows.push(Row::selectable(
                "native-review", "Check before approving",
                format!("{}\nApprove only if every detail matches. Interrupted proofs can leave notes reserved.", review.text()),
                false, UiSurface::bar().child(back).child(approve), cx,
            ));
            return true;
        }
        if let Some((accounts, index)) = &local.accounts {
            let cancel = self.state_button(
                "native-evm-cancel",
                "Back",
                false,
                |s| s.tacit.wallet.local.accounts = None,
                cx,
            );
            let Some(choice) = accounts.get(*index) else {
                rows.push(Row::sub(
                    "No available Ethereum accounts",
                    "Add an account in Wallets, or go back to create a separate Starfish wallet.",
                    cancel,
                    cx,
                ));
                return true;
            };
            let mut controls = UiSurface::bar().child(cancel);
            if accounts.len() > 1 {
                controls = controls.child(self.state_button(
                    "native-evm-next",
                    format!("Next · {} of {}", index + 1, accounts.len()),
                    disabled,
                    |s| {
                        if let Some((choices, i)) = &mut s.tacit.wallet.local.accounts
                            && !choices.is_empty()
                        {
                            *i = (*i + 1) % choices.len();
                        }
                    },
                    cx,
                ));
            }
            let selected = choice.clone();
            rows.push(Row::selectable(
                format!("native-evm-choice-{index}"),
                format!("Ethereum · {}", choice.label()),
                choice.address(),
                true,
                controls,
                cx,
            ));
            let sign = Btn::view(
                "native-evm-sign",
                "Sign and open",
                Btn::Primary,
                disabled,
                move |w: &mut WorkspaceWindow, cx| {
                    w.native_job(JobKind::UseEvm(selected.clone()), cx)
                },
                cx,
            );
            rows.push(Row::sub(
                "Open Starfish with this account",
                concat!(
                    "Cloak signs the Tacit v2 wallet message locally and saves the derived key on this device. ",
                    "Anyone with the signature controls your Starfish funds. Keep the original Ethereum backup."
                ),
                sign,
                cx,
            ));
            let restore = choice.clone();
            rows.push(Row::view_action(
                "Already have a Starfish wallet?",
                "Copy its Beta address or fingerprint first. Cloak will save only a matching wallet.",
                ("native-evm-compare", "Paste and compare…", Btn::Ghost, disabled),
                move |w: &mut WorkspaceWindow, cx| {
                    if !w.wallet_visible(cx) || w.session.read(cx).apps_paused {
                        return;
                    }
                    let clip = Secret::new(cx.read_from_clipboard().and_then(|i| i.text()).unwrap_or_default());
                    match restore.clone().require_match(&clip) {
                        Ok(checked) => w.native_job(JobKind::UseEvm(checked), cx),
                        Err(reason) => w.pf_update(cx, |s| s.set_error(reason)),
                    }
                },
                cx,
            ));
            return true;
        }
        if let Some(form) = &local.setup {
            let (advice, label) = match form.mode {
                Mode::Create => (
                    "Keep the encrypted backup and passphrase separately. Use test funds only.",
                    "Save backup…",
                ),
                Mode::Backup => (
                    "This file recovers your Starfish key only. Keep your Ethereum backup and check pending spends separately.",
                    "Save backup…",
                ),
                Mode::Restore => (
                    "Restore your .cloakstar file. Reconcile pending spends before using a restored wallet.",
                    "Open backup…",
                ),
                Mode::Import => (
                    "Use your original Tacit V2 root. Never enter an Ethereum private key or a derived seed.",
                    "Import root",
                ),
            };
            let button = |id: &'static str, label: &'static str, accept| {
                Btn::of(
                    id,
                    label,
                    Btn::Ghost,
                    disabled && accept,
                    cx.listener(move |t, _, w, cx| t.finish_starfish_setup(accept, w, cx)),
                )
            };
            rows.push(Row::sub(
                "Starfish wallet",
                advice,
                UiSurface::bar()
                    .child(button("native-close", "Cancel", false))
                    .child(button("native-setup", label, true)),
                cx,
            ));
            rows.push(Row::field_strip([UiSurface::flex_input(
                "native-secret",
                320.,
                &form.first,
                disabled,
            )
            .into_any_element()]));
            if let Some(confirm) = &form.repeat {
                rows.push(Row::field_strip([UiSurface::flex_input(
                    "native-repeat",
                    320.,
                    confirm,
                    disabled,
                )
                .into_any_element()]));
            }
            return true;
        }
        match local.exists {
            None => {
                if !local.attempted && !disabled {
                    super::super::super::shell::defer_pf(cx, |w, cx| {
                        w.native_job(JobKind::Check, cx)
                    });
                }
                rows.push(Row::sub(
                    "My Starfish wallet",
                    "Check for a wallet in this profile.",
                    Btn::view(
                        "native-check",
                        "Check",
                        Btn::Ghost,
                        disabled,
                        |w: &mut WorkspaceWindow, cx| w.native_job(JobKind::Check, cx),
                        cx,
                    ),
                    cx,
                ));
            }
            Some(false) => {
                rows.push(Row::view_action(
                    "Use an existing Ethereum account",
                    concat!(
                        "The same Ethereum key and signature recover the same Starfish identity. ",
                        "Choose a separate account to keep identities apart. Test use only."
                    ),
                    ("native-evm", "Choose account…", Btn::Primary, disabled),
                    |w: &mut WorkspaceWindow, cx| w.native_job(JobKind::ListEvm, cx),
                    cx,
                ));
                let button = |id: &'static str, label: &'static str, mode| {
                    Btn::of(
                        id,
                        label,
                        Btn::Ghost,
                        disabled,
                        cx.listener(move |t, _, window, cx| t.setup_starfish(mode, window, cx)),
                    )
                };
                rows.push(Row::sub(
                    "Other setup options",
                    "Create an isolated wallet or restore an existing Starfish wallet.",
                    UiSurface::bar()
                        .child(button("native-new", "Create", Mode::Create))
                        .child(button("native-restore", "Restore", Mode::Restore))
                        .child(button("native-import", "Import root", Mode::Import)),
                    cx,
                ));
            }
            Some(true) => {
                let receive = Btn::view(
                    "native-receive",
                    "Receive",
                    Btn::Ghost,
                    disabled,
                    |w: &mut WorkspaceWindow, cx| w.native_job(JobKind::Receive, cx),
                    cx,
                );
                let scan = Btn::view(
                    "native-scan",
                    "Scan notes",
                    Btn::Primary,
                    disabled || blocked,
                    |w: &mut WorkspaceWindow, cx| w.native_job(JobKind::Scan, cx),
                    cx,
                );
                let backup = Btn::of(
                    "native-backup",
                    "Back up…",
                    Btn::Ghost,
                    disabled,
                    cx.listener(|w, _, window, cx| w.setup_starfish(Mode::Backup, window, cx)),
                );
                rows.push(Row::sub(
                    "My Starfish wallet",
                    Format::pick(
                        blocked,
                        "Connect Tor and allow network reads to scan.",
                        "Scan public history over Tor. Keys and proof generation stay in Cloak.",
                    ),
                    UiSurface::bar().child(receive).child(backup).child(scan),
                    cx,
                ));
            }
        }
        false
    }

    pub(super) fn prepare_row(
        &self,
        panel: &WalletPanel,
        draft: &StarfishProposal,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let exit = draft.action == "emergencyExit";
        let needs_address = exit || draft.action == "deposit";
        let source = panel.local.history.clone();
        let hint = match &source {
            None => "Scan your wallet for an up-to-date balance first.",
            Some(cp) if cp.frozen != exit => {
                "A frozen pool requires emergency recovery. Payments require an active pool."
            }
            Some(_) if exit => {
                "Copy your lowercase payout address and select recovery evidence for this checkpoint."
            }
            Some(_) if needs_address => {
                "Copy your Ethereum refund address before checking the deposit."
            }
            Some(_) => {
                "Check the actual payout, destination and fees in your wallet before approving."
            }
        };
        let disabled = busy || source.as_ref().is_none_or(|cp| cp.frozen != exit);
        let proposal = draft.clone();
        let button = Btn::view(
            "native-quote",
            "Check details",
            Btn::Primary,
            disabled,
            move |w: &mut WorkspaceWindow, cx| {
                if let Some(cp) = source.clone() {
                    let dest = if needs_address {
                        cx.read_from_clipboard()
                            .and_then(|i| i.text())
                            .unwrap_or_default()
                            .trim()
                            .to_owned()
                    } else {
                        String::new()
                    };
                    w.native_job(JobKind::Quote(cp, proposal.clone(), dest), cx);
                }
            },
            cx,
        );
        Row::sub("Review in Cloak", hint, button, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn revocation_reaches_a_job_even_if_render_retains_local_state() {
        let mut panel = WalletPanel::default();
        panel.local.run = Some(Arc::new(Running {
            id: "test".into(),
            label: "Checking",
            network: false,
            stopped: AtomicBool::new(false),
        }));
        let rendering = panel.clone();
        panel.reset();
        assert!(!panel.busy());
        assert!(rendering.local.run.unwrap().stopped.load(Ordering::Acquire));
    }
}
