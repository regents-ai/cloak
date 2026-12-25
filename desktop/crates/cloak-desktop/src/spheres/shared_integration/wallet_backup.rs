//! Ask once, before generating a key. Only the selected destination and the
//! passphrase travel to the original view, never a wallet key.
use std::cell::Cell;
use std::rc::Rc;

use cloak_core::credentials::NewWalletBackup;
use cloak_core::vault::WalletRecoveryVault;
use cloak_ui_kit::InputCap;
use gpui_kit::component::input::Input;

use super::*;

pub(crate) fn choose_new_wallet_backup<V: 'static>(
    service: &DesktopService,
    window_id: &str,
    title: &'static str,
    window: &mut Window,
    cx: &mut Context<V>,
    submit: impl Fn(&mut V, NewWalletBackup, &mut Context<V>) + 'static,
) {
    let Ok(initial) = service.snapshot() else {
        return;
    };
    let svc = service.clone();
    let id = window_id.to_string();
    let current = Rc::new(move |cx: &App| {
        BreakUiHarness::mode_for(&id, cx) == BreakUiMode::Normal
            && !svc.is_fixture_mode()
            && svc.snapshot().is_ok_and(|s| {
                !s.locked
                    && s.service_generation == initial.service_generation
                    && s.policy_epoch == initial.policy_epoch
                    && s.private_unlocked == initial.private_unlocked
            })
    });
    if !current(cx) {
        return;
    }
    let weak = cx.weak_entity();
    let fields = ["Backup passphrase · 12+ characters", "Confirm passphrase"]
        .map(|hint| cx.new(|cx| InputCap::capped_input(window, cx, hint, 256).masked(true)));
    let submit = Rc::new(submit);
    let note = Rc::new(Cell::new(
        "Keep a copy off this device. Store the passphrase separately.",
    ));
    window.open_dialog(cx, move |dialog, _, cx| {
        let action = {
            let fields = fields.clone();
            let (weak, current, submit, note) =
                (weak.clone(), current.clone(), submit.clone(), note.clone());
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                if !current(cx) {
                    w.close_dialog(cx);
                    return;
                }
                let pass = fields[0].read(cx).value();
                if pass.trim().chars().count() < WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH {
                    note.set("Use at least 12 characters.");
                    w.refresh();
                    return;
                }
                if pass != fields[1].read(cx).value() {
                    note.set("The passphrases don’t match.");
                    w.refresh();
                    return;
                }
                let passphrase = pass.to_string().into();
                let name = format!(
                    "cloak-{}-{}.cloakvault",
                    title.to_lowercase().replace(' ', "-"),
                    chrono::Utc::now().format("%Y%m%d-%H%M%S")
                );
                let picker = choose_backup_file(cx, Some(&name), "Save encrypted backup");
                let (weak, current, submit) = (weak.clone(), current.clone(), submit.clone());
                let window = w.window_handle();
                w.close_dialog(cx);
                cx.spawn(async move |cx| {
                    let destination = match picker.await {
                        Ok(Some(path)) => path,
                        Ok(None) => return,
                        Err(message) => {
                            let _ = cx.update_window(window, |_, w, cx| {
                                if current(cx) {
                                    drop(w.prompt(
                                        gpui::PromptLevel::Warning,
                                        message,
                                        None,
                                        &["OK"],
                                        cx,
                                    ));
                                }
                            });
                            return;
                        }
                    };
                    let _ = weak.update(cx, |view, cx| {
                        if current(cx) {
                            submit(
                                view,
                                NewWalletBackup {
                                    destination,
                                    passphrase,
                                },
                                cx,
                            );
                        }
                    });
                })
                .detach();
            }
        };
        let cancel = Btn::act("wallet-backup-cancel", "Cancel", Btn::Ghost, |_, w, cx| {
            w.close_dialog(cx)
        });
        let save = Btn::of(
            "wallet-backup-save",
            "Create & Back Up…",
            Btn::Primary,
            !current(cx),
            action,
        );
        let clear = fields.clone();
        dialog
            .title(title)
            .centered()
            .w(px(420.))
            .child(UiSurface::quiet(note.get(), cx))
            .when(current(cx), |d| {
                d.children(fields.iter().map(|f| Input::new(f).mask_toggle().w_full()))
            })
            .footer(Btn::pair(cancel, save))
            .on_close(move |_, w, cx| {
                for field in &clear {
                    field.update(cx, |s, cx| s.set_value("", w, cx));
                }
            })
    });
}
