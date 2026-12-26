//! Pick a payer for one future task without navigating away from the draft.
use super::*;
use cloak_core::shared_wallet::{Account, Connection, ConnectionState, is_antseed};
use cloak_desktop_service::domains::shared_wallet::{Action, Snapshot};
use cloak_ui_kit::InputCap;
use gpui_kit::component::input::{Input, InputEvent};
use std::cell::Cell;
use std::rc::Rc;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum PayerTask {
    Antseed,
    OpenRouter(cloak_core::openrouter_credits::OpenRouterTempoToken),
}

impl PayerTask {
    fn role(self, s: &Snapshot, chosen: Option<Uuid>) -> Option<&Connection> {
        if matches!(self, Self::OpenRouter(_)) {
            return s.connections.iter().find(|c| c.app == "openrouter.credits");
        }
        let slots = || s.connections.iter().filter(|c| is_antseed(&c.app));
        // A linked choice is a selection, not a rebind. A replacement affects
        // only the displayed slot. Never fill an explicit disconnect silently.
        chosen
            .and_then(|id| slots().find(|c| c.account_id == Some(id)))
            .or_else(|| slots().find(|c| Some(&c.app) == s.preferred_antseed.as_ref()))
            .or_else(|| slots().find(|c| c.state == ConnectionState::Unconfigured))
    }

    fn change(self, c: &Connection, id: Uuid) -> Action {
        let app = c.app.clone();
        match self {
            Self::Antseed => Action::AntseedPayer {
                app,
                account_id: id,
                reconnect: c.account_id != Some(id),
            },
            Self::OpenRouter(_) => Action::Connect {
                app,
                account_id: id,
            },
        }
    }
}

fn name(account: &Account) -> String {
    format!(
        "{} · {}",
        account.label,
        Format::middle_truncate(&account.address, 16)
    )
}

pub(crate) fn choose_payer<V: 'static>(
    service: &DesktopService,
    window_id: &str,
    task: PayerTask,
    draft: String,
    w: &mut Window,
    cx: &mut Context<V>,
    complete: fn(&mut V, Result<(), String>, &mut Context<V>),
) {
    let Ok(start) = service.snapshot() else {
        return;
    };
    let svc = service.clone();
    let window_id = window_id.to_string();
    let current = Rc::new(move |cx: &App| {
        BreakUiHarness::mode_for(&window_id, cx) == BreakUiMode::Normal
            && !svc.is_fixture_mode()
            && !svc.has_external_readonly_host()
            && svc.snapshot().is_ok_and(|s| {
                !s.locked
                    && s.service_generation == start.service_generation
                    && s.policy_epoch == start.policy_epoch
                    && s.private_unlocked == start.private_unlocked
            })
    });
    if !current(cx) {
        return;
    }
    let service = service.clone();
    let load = service.clone();
    let window = w.window_handle();
    let weak = cx.weak_entity();
    cx.spawn(async move |_, cx| {
        let result = cx.background_executor().spawn(async move { load.shared_wallet_snapshot() }).await;
        let _ = cx.update_window(window, |_, w, cx| {
            if !current(cx) || weak.upgrade().is_none() {
                return;
            }
            let mut snapshot = match result {
                Ok(snapshot) => snapshot,
                Err(err) => {
                    drop(w.prompt(PromptLevel::Warning, "Couldn’t load accounts", Some(&err), &["OK"], cx));
                    return;
                }
            };
            let (app, network) = match task {
                PayerTask::Antseed => ("Antseed", "USDC on Base".to_owned()),
                PayerTask::OpenRouter(asset) => ("OpenRouter", format!("{} on Tempo", asset.symbol())),
            };
            let current_id = task.role(&snapshot, None)
                .filter(|r| task != PayerTask::Antseed || snapshot.preferred_antseed.as_ref() == Some(&r.app))
                .and_then(|r| r.account_id);
            snapshot.accounts.retain(|a| !a.archived);
            snapshot.accounts.sort_by_key(|a| Some(a.id) != current_id);
            let selection = Rc::new(Cell::new((current_id, None::<usize>)));
            let input = cx.new(|cx| InputCap::capped_input(w, cx, "Find by name or address", 100));
            let reset = selection.clone();
            w.subscribe(&input, cx, move |_, event: &InputEvent, w, _| {
                if matches!(event, InputEvent::Change) {
                    reset.set((None, None));
                    w.refresh();
                }
            }).detach();
            let revision = snapshot.revision;
            w.open_dialog(cx, move |dialog, _, cx| {
                let dialog = dialog.title(format!("Pay for {app}")).centered().w(px(475.));
                if !current(cx) {
                    return dialog.child(UiSurface::quiet("Unlock and reopen the payer list.", cx));
                }
                let (chosen, replacement) = selection.get();
                let account = |id| snapshot.accounts.iter().find(|a| Some(a.id) == id);
                let query = input.read(cx).value().trim().to_lowercase();
                let mut rows = v_flex().id("wallet-eligible").max_h(px(198.)).overflow_y_scroll().gap_1();
                let mut matches = snapshot.accounts.iter().filter(|a| {
                    a.label.to_lowercase().contains(&query) || a.address.to_lowercase().contains(&query)
                }).peekable();
                if matches.peek().is_none() {
                    let explanation = if snapshot.accounts.is_empty() {
                        "Create or restore a wallet in Wallets first."
                    } else {
                        "No matching account."
                    };
                    rows = rows.child(UiSurface::quiet(explanation, cx));
                }
                for a in matches {
                    let id = a.id;
                    let pick = selection.clone();
                    let suffix = if Some(id) == current_id { " · Current" } else { "" };
                    rows = rows.child(Btn::toggle(
                        format!("payer-{id}"), format!("{}{suffix}", name(a)), chosen == Some(id),
                        move |_, w, _| {
                            pick.set((Some(id), None));
                            w.refresh();
                        },
                    ));
                }
                let mut dialog = dialog.child(UiSurface::quiet_wrap(format!("{draft} · {network}"), cx))
                    .child(Input::new(&input).w_full()).child(rows);
                let picked = account(chosen);
                let mut role = picked.and_then(|a| task.role(&snapshot, Some(a.id)));
                if task == PayerTask::Antseed && picked.is_some() && role.is_none() {
                    dialog = dialog.child(UiSurface::quiet_wrap("Choose the Antseed connection to change.", cx));
                    for (index, slot) in snapshot.connections.iter().enumerate().filter(|(_, c)| is_antseed(&c.app)) {
                        let active = replacement == Some(index);
                        if active {
                            role = Some(slot);
                        }
                        let previous = match account(slot.account_id) {
                            Some(a) => name(a),
                            None if slot.state == ConnectionState::Disconnected => "Disconnected".into(),
                            _ => "Unavailable".into(),
                        };
                        let label = format!("{} · {previous}", slot.label);
                        let pick = selection.clone();
                        dialog = dialog.child(Btn::toggle(format!("payer-slot-{index}"), label, active, move |_, w, _| {
                            pick.set((chosen, Some(index)));
                            w.refresh();
                        }));
                    }
                }
                let choice = picked.zip(role);
                if let Some((a, c)) = choice {
                    let detail = match account(c.account_id) {
                        Some(p) if p.id != a.id => format!("{} · Replace {} with {}", c.label, name(p), a.label),
                        None if c.state == ConnectionState::Disconnected => format!("Reconnect {} to {}", c.label, a.label),
                        _ => format!("{} · {}", c.label, a.label),
                    };
                    dialog = dialog.child(UiSurface::quiet_wrap(detail, cx))
                        .child(UiSurface::quiet_wrap(a.address.clone(), cx));
                }
                let change = choice.map(|(a, c)| (a.id, c.clone()));
                let disabled = change.as_ref().is_none_or(|(id, _)| Some(*id) == current_id);
                let (live, svc, target) = (current.clone(), service.clone(), weak.clone());
                let confirm = Btn::primary("payer-use", format!("Use for {app}"), disabled, move |_, w, cx| {
                    w.close_dialog(cx);
                    if !live(cx) {
                        return;
                    }
                    let Some((id, role)) = change.as_ref() else { return };
                    let action = task.change(role, *id);
                    let (live, svc, target) = (live.clone(), svc.clone(), target.clone());
                    cx.spawn(async move |cx| {
                        let result = cx.background_executor().spawn(async move {
                            svc.shared_wallet_apply(revision, action).map(|_| ())
                        }).await;
                        let _ = target.update(cx, |v, cx| {
                            if live(cx) {
                                complete(v, result, cx);
                            }
                        });
                    }).detach();
                });
                let cancel = Btn::ghost("payer-cancel", "Cancel", |_, w, cx| w.close_dialog(cx));
                dialog.child(UiSurface::quiet_wrap(
                    "Future payments only. No funds move. Reusing an address can link activity across apps.", cx,
                )).footer(Btn::pair(cancel, confirm))
            });
        });
    }).detach();
}

pub(crate) fn show_receive<V: 'static>(
    service: &DesktopService,
    address: &str,
    token: Option<cloak_core::openrouter_credits::OpenRouterTempoToken>,
    w: &mut Window,
    cx: &mut Context<V>,
) {
    let Ok(session) = service.snapshot() else {
        return;
    };
    if session.locked || service.is_fixture_mode() || service.has_external_readonly_host() {
        return;
    }
    let (symbol, chain, contract) = match token {
        Some(asset) => (asset.symbol(), "Tempo", asset.contract()),
        None => (
            "USDC",
            "Base",
            cloak_core::x402_exact::BASE_MAINNET_USDC_CONTRACT,
        ),
    };
    let info = format!(
        "Your address on {chain}\n{address}\n\n{symbol} contract\n{contract}\n\nReceiving funds here does not buy credits."
    );
    let prompt = w.prompt(
        PromptLevel::Info,
        &format!("Receive {symbol} on {chain}"),
        Some(&info),
        &["Cancel", "Copy address"],
        cx,
    );
    let svc = service.clone();
    let addr = address.to_owned();
    cx.spawn(async move |weak, cx| {
        if !matches!(prompt.await, Ok(1)) {
            return;
        }
        let read = svc.clone();
        let Ok(snapshot) = cx
            .background_executor()
            .spawn(async move { read.shared_wallet_snapshot() })
            .await
        else {
            return;
        };
        let role = if token.is_some() {
            Some("openrouter.credits")
        } else {
            snapshot.preferred_antseed.as_deref()
        };
        let id = snapshot
            .connections
            .iter()
            .find(|r| Some(r.app.as_str()) == role)
            .and_then(|r| r.account_id);
        let _ = weak.update(cx, |_, cx| {
            if svc.snapshot().is_ok_and(|s| {
                !s.locked
                    && s.service_generation == session.service_generation
                    && s.policy_epoch == session.policy_epoch
            }) && snapshot
                .accounts
                .iter()
                .any(|a| Some(a.id) == id && !a.archived && a.address == addr)
            {
                cx.write_to_clipboard(ClipboardItem::new_string(addr));
            }
        });
    })
    .detach();
}
