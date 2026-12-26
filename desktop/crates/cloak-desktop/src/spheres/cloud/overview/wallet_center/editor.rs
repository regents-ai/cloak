//! Only a short-lived encrypted-backup password may wait for the native path picker.
//! The wallet list, stored account labels and diagnostic messages never contain it.
use super::*;
use crate::spheres::shared_integration::choose_backup_file;
use cloak_ui_kit::InputCap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Form {
    Create,
    Fresh,
    Import,
    Restore,
    Backup(Uuid),
}

impl Form {
    fn title(self) -> &'static str {
        match self {
            Self::Create => "Create wallet",
            Self::Fresh => "Start fresh",
            Self::Import => "Import phrase",
            Self::Restore => "Restore .cloakseed",
            Self::Backup(_) => "Back up wallet",
        }
    }

    fn explanation(self) -> &'static str {
        match self {
            Self::Create => {
                "Save a new encrypted .cloakseed backup and keep its password \
                    separately. Cloak verifies the file before adding the wallet."
            }
            Self::Fresh => {
                "Creates an independent wallet. Your other accounts, funds and \
                    connections stay where they are. After creation, choose Make default \
                    and reconnect apps individually."
            }
            Self::Import => {
                "Use an English BIP39 phrase without an extra BIP39 passphrase. Cloak \
                    starts with the first standard Ethereum address. Verify it before use. \
                    Keep your original backup."
            }
            Self::Restore => {
                "Restore one encrypted wallet with its saved address range. App \
                    connections and agent permissions stay on the original device."
            }
            Self::Backup(_) => {
                "Save this wallet with its current address range. Keep the encrypted \
                    file and password separately."
            }
        }
    }

    fn writes(self) -> bool {
        matches!(self, Self::Create | Self::Fresh | Self::Backup(_))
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
        let name = matches!(form, Form::Create | Form::Fresh | Form::Import)
            .then(|| field("Wallet name", 96, false));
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

    pub(super) fn render(&self, scope: Scope, cx: &mut Context<WorkspaceWindow>) -> Stateful<Div> {
        let submit = match self.form {
            Form::Import => "Import wallet",
            Form::Restore => "Choose backup…",
            _ => "Save encrypted backup…",
        };
        UiSurface::card("wallet-editor", cx)
            .child(UiSurface::heading_sm(self.form.title()))
            .child(UiSurface::quiet(self.form.explanation(), cx))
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
                    Form::Fresh => "fresh".into(),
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
    if matches!(form, Form::Create | Form::Fresh | Form::Import) && name.is_empty() {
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
                    Form::Create | Form::Fresh => Mutation::Create {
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
        assert!(validate_editor(Form::Fresh, "Business", "long enough pass", false).is_err());
        assert!(validate_editor(Form::Create, "Personal", "short", true).is_err());
        assert!(validate_editor(Form::Backup(Uuid::nil()), "", "long enough pass", true).is_ok());
        assert!(validate_editor(Form::Import, "Study", &"word ".repeat(12), false).is_ok());
        assert!(validate_editor(Form::Import, "Study", &"word ".repeat(11), false).is_err());
    }
}
