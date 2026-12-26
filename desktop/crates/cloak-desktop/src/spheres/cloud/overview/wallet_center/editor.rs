//! Only a short-lived encrypted-backup password may wait for the native path picker.
//! The wallet list, stored account labels and diagnostic messages never contain it.
use super::*;
use crate::spheres::shared_integration::choose_backup_file;
use cloak_ui_kit::InputCap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    Create,
    Import,
    Restore,
    Backup(Uuid),
}

impl Form {
    fn title(self) -> &'static str {
        match self {
            Self::Create => "New wallet",
            Self::Import => "Import phrase",
            Self::Restore => "Restore .cloakseed",
            Self::Backup(_) => "Back up .cloakseed",
        }
    }

    fn explanation(self) -> &'static str {
        match self {
            Self::Create => {
                "Creates a separate wallet root and saves a verified encrypted .cloakseed backup. \
                Existing accounts, funds, and app connections stay untouched; choose Make default \
                or reconnect apps individually afterward."
            }
            Self::Import => {
                "Adds a separate wallet from an English BIP39 phrase without an extra BIP39 \
                passphrase. Cloak starts at address #1 (m/44'/60'/0'/0/0); use Add address \
                afterward to reach later indices. Verify the address before funding."
            }
            Self::Restore => {
                "Restores one shared wallet root and its saved address range from a .cloakseed \
                file under fresh local IDs. App connections, agent permissions, unsigned drafts, \
                and payment history are not in this file. Existing accounts stay unchanged."
            }
            Self::Backup(_) => {
                "Saves this shared wallet root and all of its currently derived addresses into \
                one encrypted .cloakseed file. Keep the file and password separate. Connections, \
                grants, and payment history stay on this device."
            }
        }
    }

    fn writes(self) -> bool {
        matches!(self, Self::Create | Self::Backup(_))
    }
}

#[derive(Clone)]
pub(super) struct Editor {
    form: Form,
    name: Option<Entity<InputState>>,
    secret: Entity<InputState>,
    confirm: Option<Entity<InputState>>,
}

impl Editor {
    fn new(form: Form, w: &mut Window, cx: &mut App) -> Self {
        let mut field = |title: &'static str, cap: usize, masked: bool| {
            cx.new(|cx| InputCap::capped_input(w, cx, title, cap).masked(masked))
        };
        let name =
            matches!(form, Form::Create | Form::Import).then(|| field("Wallet name", 96, false));
        let hint = if form == Form::Import {
            "Recovery words in order"
        } else {
            "Backup password · 12+ characters"
        };
        let secret = field(hint, 512, true);
        let confirm = form.writes().then(|| field("Confirm password", 512, true));
        Self {
            form,
            name,
            secret,
            confirm,
        }
    }

    fn clear(&self, w: &mut Window, cx: &mut App) {
        for field in [
            self.name.as_ref(),
            Some(&self.secret),
            self.confirm.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            field.update(cx, |s, cx| s.set_value("", w, cx));
        }
    }

    pub(super) fn render(
        &self,
        snapshot: &Snapshot,
        scope: Scope,
        cx: &mut Context<WorkspaceWindow>,
    ) -> Stateful<Div> {
        let submit = match self.form {
            Form::Import => "Import wallet",
            Form::Restore => "Choose .cloakseed…",
            Form::Create | Form::Backup(_) => "Save encrypted .cloakseed…",
        };
        let backup_scope = match self.form {
            Form::Backup(wallet_id) => {
                let mut count = 0usize;
                let mut root = None;
                for account in &snapshot.accounts {
                    if account.wallet_id == Some(wallet_id) {
                        count += 1;
                        if account.index == 0 || root.is_none() {
                            root = Some(account);
                        }
                    }
                }
                let name = root.map_or("Shared wallet", |a| a.label.as_str());
                let prev = match root.and_then(|a| a.backed_up_count) {
                    Some(n) => format!("last verified backup covered {n} of {count}"),
                    None => "prior backup coverage unknown".to_owned(),
                };
                Some(format!(
                    "Scope · {name} · {} ({prev}; verified on save).",
                    Format::plural(count, "address", "addresses")
                ))
            }
            _ => None,
        };
        UiSurface::card("wallet-editor", cx)
            .child(UiSurface::heading_sm(self.form.title()))
            .child(UiSurface::quiet(self.form.explanation(), cx))
            .when_some(backup_scope, |panel, note| {
                panel.child(UiSurface::quiet(note, cx))
            })
            .when(self.form == Form::Restore, |panel| {
                panel.child(
                    UiSurface::bar()
                        .justify_between()
                        .child(UiSurface::quiet(
                            "Have a .cloakvault for independent keys, or a .cloakstar / shielded \
                            backup?",
                            cx,
                        ))
                        .child(Btn::v_win_act(
                            "wallet-restore-open-vault",
                            "Open .cloakvault recovery",
                            Btn::Ghost,
                            |v: &mut WorkspaceWindow, w, cx| {
                                if let Some(form) =
                                    v.overview_ui_mut(cx).wallet_center.editor.take()
                                {
                                    form.clear(w, cx);
                                }
                                v.open_cloakvault_recovery(cx);
                            },
                            cx,
                        )),
                )
            })
            .when_some(self.name.as_ref(), |panel, name| {
                panel.child(Input::new(name).id("wallet-name").w_full())
            })
            .child(
                Input::new(&self.secret)
                    .id("wallet-recovery-secret")
                    .w_full(),
            )
            .when_some(self.confirm.as_ref(), |panel, confirm| {
                panel.child(Input::new(confirm).id("wallet-confirm").w_full())
            })
            .child(Btn::pair(
                Btn::v_win_act(
                    "wallet-cancel",
                    "Cancel",
                    Btn::Ghost,
                    |v: &mut WorkspaceWindow, w, cx| {
                        if let Some(form) = v.overview_ui_mut(cx).wallet_center.editor.take() {
                            form.clear(w, cx);
                        }
                        v.update_cloud_ui(cx, |ui| ui.wallet_center.status = None);
                    },
                    cx,
                ),
                Btn::v_win_act(
                    "wallet-save",
                    submit,
                    Btn::Primary,
                    move |v: &mut WorkspaceWindow, w, cx| v.submit_wallet_editor(scope, w, cx),
                    cx,
                ),
            ))
    }
}

impl Panel<'_> {
    pub(super) fn edit_button(&self, form: Form, cx: &Context<WorkspaceWindow>) -> Button {
        let scope = self.scope;
        let kind = if form == Form::Create {
            Btn::Primary
        } else {
            Btn::Secondary
        };
        Btn::v_win(
            format!(
                "wallet-edit-{}",
                match form {
                    Form::Backup(id) => format!("{id}"),
                    Form::Create => "create".into(),
                    Form::Import => "import".into(),
                    Form::Restore => "restore".into(),
                }
            ),
            form.title(),
            kind,
            self.disabled,
            move |view: &mut WorkspaceWindow, w, cx| {
                if view.wallet_scope(cx) != Some(scope) {
                    return;
                }
                let editor = Editor::new(form, w, cx);
                if let Some(name) = editor.name.as_ref() {
                    if form == Form::Create
                        && view.cloud_state(cx).is_some_and(|ui| {
                            ui.wallet_center
                                .snapshot
                                .as_ref()
                                .is_some_and(|s| s.accounts.is_empty())
                        })
                    {
                        name.update(cx, |s, cx| s.set_value("Personal", w, cx));
                    }
                    w.focus(&name.focus_handle(cx), cx);
                } else {
                    w.focus(&editor.secret.focus_handle(cx), cx);
                }
                view.update_cloud_ui(cx, |ui| {
                    ui.wallet_center.editor = Some(editor);
                    ui.wallet_center.status = None;
                });
            },
            cx,
        )
    }
}

fn validate_editor(
    form: Form,
    name: &str,
    secret: &str,
    matches: bool,
) -> Result<(), &'static str> {
    if matches!(form, Form::Create | Form::Import) && name.is_empty() {
        return Err("Enter a wallet name.");
    }
    if form == Form::Import {
        if !matches!(secret.split_whitespace().count(), 12 | 15 | 18 | 21 | 24) {
            return Err("Enter 12, 15, 18, 21 or 24 recovery words.");
        }
    } else if secret.trim().chars().count() < 12 {
        return Err("Use a password with at least 12 characters.");
    } else if form.writes() && !matches {
        return Err("The passwords don’t match.");
    }
    Ok(())
}

impl WorkspaceWindow {
    fn submit_wallet_editor(&self, scope: Scope, w: &mut Window, cx: &mut Context<Self>) {
        if self.wallet_scope(cx) != Some(scope) {
            return;
        }
        let ui = self.overview_ui_mut(cx);
        if !ui.terms_accepted {
            return;
        }
        let Some(editor) = ui.wallet_center.editor.clone() else {
            return;
        };
        let form = editor.form;
        let label = read_opt_input(&editor.name, cx).trim().to_owned();
        let mut secret = SecretBuf::new(editor.secret.read(cx).value().to_string());
        let identical = editor
            .confirm
            .as_ref()
            .is_some_and(|i| i.read(cx).value().as_str() == secret.as_str());
        if let Err(msg) = validate_editor(form, &label, &secret, identical) {
            self.update_cloud_ui(cx, |ui| ui.wallet_center.status = Some(Err(msg.into())));
            return;
        }
        editor.clear(w, cx);
        let center = &mut self.overview_ui_mut(cx).wallet_center;
        center.editor = None;
        center.status = None;
        if form == Form::Import {
            self.run_wallet_update(
                scope,
                Some(Mutation::Import {
                    label,
                    phrase: std::mem::take(&mut *secret),
                }),
                cx,
            );
            return;
        }
        let seq = center.operation.begin();
        let slot = Arc::new(std::sync::Mutex::new(Some(secret)));
        center.pending_password = Some(slot.clone());
        let name = form
            .writes()
            .then(|| format!("cloak-{}.cloakseed", Utc::now().format("%Y%m%d-%H%M%S")));
        let picker = choose_backup_file(cx, name.as_deref(), "Choose encrypted wallet backup");
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let picked = picker.await;
            let _ = weak.update(cx, |this, cx| {
                let center = &mut this.overview_ui_mut(cx).wallet_center;
                if !center.operation.finish_if(seq) {
                    return;
                }
                center.pending_password = None;
                let Some(mut secret) = slot.lock().ok().and_then(|mut g| g.take()) else {
                    return cx.notify();
                };
                let current = Scope {
                    sequence: seq,
                    ..scope
                };
                if this.wallet_scope(cx) != Some(current) {
                    return cx.notify();
                }
                let path = match picked {
                    Ok(Some(path)) => path,
                    Ok(None) => return cx.notify(),
                    Err(msg) => {
                        return this.update_cloud_ui(cx, |ui| {
                            ui.wallet_center.status = Some(Err(msg.into()))
                        });
                    }
                };
                let passphrase = std::mem::take(&mut *secret);
                let action = match form {
                    Form::Create => Mutation::Create {
                        label,
                        path,
                        passphrase,
                    },
                    Form::Restore => Mutation::Restore { path, passphrase },
                    Form::Backup(wallet_id) => Mutation::Backup {
                        wallet_id,
                        path,
                        passphrase,
                    },
                    Form::Import => return,
                };
                this.run_wallet_update(current, Some(action), cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Form, Uuid, validate_editor};
    #[test]
    fn creation_checks_password_confirmation_and_import_uses_the_phrase() {
        assert!(validate_editor(Form::Create, "Business", "long enough pass", false).is_err());
        assert!(validate_editor(Form::Create, "Personal", "short", true).is_err());
        assert!(validate_editor(Form::Backup(Uuid::nil()), "", "long enough pass", true).is_ok());
        assert!(validate_editor(Form::Import, "Study", &"word ".repeat(12), false).is_ok());
        assert!(validate_editor(Form::Import, "Study", &"word ".repeat(11), false).is_err());
    }
}
