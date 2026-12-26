//! Handle the file picker and passphrase for a wallet backup or restore.
use super::*;

impl WorkspaceWindow {
    pub(super) fn focus_vault_passphrase(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return;
        }
        let existing = self.overview_ui_mut(cx).vault_passphrase_input.clone();
        let input = existing.unwrap_or_else(|| {
            let [pass, confirm] = [
                "Recovery passphrase (12+ characters)…",
                "Confirm recovery passphrase…",
            ]
            .map(|h| {
                cx.new(|cx| cloak_ui_kit::InputCap::capped_input(window, cx, h, 256).masked(true))
            });
            let st = self.overview_ui_mut(cx);
            st.vault_passphrase_input = Some(pass.clone());
            st.vault_confirm_input = Some(confirm);
            pass
        });
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn clear_vault_passphrase_inputs(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for input in self
            .overview_ui_mut(cx)
            .vault_inputs()
            .into_iter()
            .flatten()
        {
            input.update(cx, |s, cx| {
                s.set_value(String::new(), window, cx);
                s.set_masked(true, window, cx);
            });
        }
    }

    pub(super) fn trigger_vault_picker(
        &self,
        action: VaultAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_cloud_session_observer(cx);
        let Some(session) = self.cloud_overview_session(cx) else {
            return self.clear_vault_passphrase_inputs(window, cx);
        };
        let generation = session.service_generation;
        let st = self.overview_ui_mut(cx);
        let (terms, [input, confirm]) = (st.terms_accepted, st.vault_inputs());
        let pass = SecretBuf::new(read_opt_input(&input, cx));
        let matches = !action.writes_backup()
            || confirm.is_some_and(|i| i.read(cx).value().as_str() == pass.as_str());
        self.clear_vault_passphrase_inputs(window, cx);
        let problem = if action.needs_terms() && !terms {
            Some("Accept the self-custody terms before exporting or importing wallets.".into())
        } else if action.writes_backup()
            && pass.trim().chars().count() < WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH
        {
            Some(format!(
                "Use a recovery passphrase of at least {} characters.",
                WalletRecoveryVault::MINIMUM_PASSPHRASE_LENGTH
            ))
        } else if !matches {
            Some("Recovery passphrase and confirmation do not match.".into())
        } else if pass.trim().is_empty() {
            Some("Enter the archive passphrase before selecting a .cloakvault file.".into())
        } else {
            None
        };
        if let Some(msg) = problem {
            return self.update_cloud_ui(cx, |st| st.vault_status_note = Some(msg));
        }
        let data_dir = self.service.data_dir();
        let prompt = action.prompt();
        let suggested = action.writes_backup().then(|| {
            let name = match action {
                VaultAction::Create(kind) => kind.title().replace(' ', "-"),
                _ => "cloak-recovery".to_owned(),
            };
            format!("{name}-{}.cloakvault", Utc::now().format("%Y%m%d-%H%M%S"))
        });
        let (selection, choice) = if let VaultAction::RestoreOne(index) = action {
            let Some(archive) = &self.overview_ui_mut(cx).verified_archive else {
                return;
            };
            (
                Task::ready(Ok(Some(archive.path.clone()))),
                Some((archive.digest, index)),
            )
        } else {
            self.overview_ui_mut(cx).verified_archive = None;
            (
                crate::spheres::shared_integration::choose_backup_file(
                    cx,
                    suggested.as_deref(),
                    prompt,
                ),
                None,
            )
        };
        let pass_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(pass)));
        let op_gen = {
            let st = self.overview_ui_mut(cx);
            if let Some(prev) = st.pending_vault_passphrase.replace(pass_slot.clone())
                && let Ok(mut g) = prev.lock()
            {
                *g = None;
            }
            st.begin_vault_operation(format!("{prompt}…"))
        };
        cx.notify();
        let svc = self.service.clone();
        cx.spawn(async move |weak, cx| {
            let selected = selection.await;
            let pass = pass_slot.lock().ok().and_then(|mut g| g.take());
            let ready = weak.update(cx, |this, cx| {
                let unlocked = this
                    .cloud_overview_session(cx)
                    .is_some_and(|s| s.service_generation == generation);
                let st = this.overview_ui_mut(cx);
                if st.vault_op.gen_id != op_gen {
                    return None;
                }
                st.pending_vault_passphrase = None;
                let note = match (selected, pass) {
                    _ if !unlocked || (action.needs_terms() && !st.terms_accepted) => {
                        "Operation cancelled because the session changed."
                    }
                    (Ok(Some(path)), Some(pass)) => return Some((path, pass)),
                    (Err(msg), _) => msg,
                    _ => "Archive selection cancelled.",
                };
                st.vault_op.finish_if(op_gen);
                st.vault_status_note = Some(note.into());
                cx.notify();
                None
            });
            let Ok(Some((path, pass))) = ready else {
                return;
            };
            let res = cx
                .background_executor()
                .spawn(async move {
                    ensure!(
                        svc.snapshot()
                            .is_ok_and(|s| !s.locked && s.service_generation == generation),
                        "Operation cancelled because the session changed."
                    );
                    let msg = match action {
                        VaultAction::Create(_) | VaultAction::Export => svc
                            .save_cloud_wallet_backup(
                                generation,
                                &path,
                                pass.as_str(),
                                match action {
                                    VaultAction::Create(kind) => Some(kind),
                                    _ => None,
                                },
                            )?,
                        VaultAction::Import | VaultAction::RestoreOne(_) => {
                            svc.import_cloud_wallets(generation, &path, pass.as_str(), choice)?
                        }
                        VaultAction::Verify => {
                            let bytes = EncryptedCredentialStore::read_cloakvault(&path)
                                .map_err(redacted_error)?;
                            let (summary, archive) =
                                verify_cloakvault_bytes(path, &bytes, pass.as_str())?;
                            return Ok::<_, String>((summary, None, Some(archive)));
                        }
                    };
                    drop(pass);
                    Ok((
                        msg,
                        Some(inspect_vault_and_backups_readonly(&data_dir)),
                        None,
                    ))
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let unlocked = this
                    .cloud_overview_session(cx)
                    .is_some_and(|s| s.service_generation == generation);
                let st = this.overview_ui_mut(cx);
                if !st.vault_op.finish_if(op_gen) {
                    return;
                }
                if !unlocked || (action.needs_terms() && !st.terms_accepted) {
                    st.vault_status_note = None;
                    return cx.notify();
                }
                let ok = res.is_ok();
                let changed = matches!(
                    action,
                    VaultAction::Import | VaultAction::RestoreOne(_) | VaultAction::Create(_)
                ) && ok;
                st.vault_status_note = Some(match res {
                    Ok((msg, report, archive)) => {
                        if let Some(archive) = archive {
                            st.verified_archive = Some(archive);
                        }
                        if let Some(r) = report {
                            st.vault_disk_report = Some(r);
                        }
                        msg
                    }
                    Err(err) => format!("{} failed: {err}", action.fail_label()),
                });
                if ok {
                    st.wallet_setup = None;
                }
                if changed {
                    let in_wallets = st.active_tab == CloudTab::Wallets;
                    if in_wallets {
                        st.wallet_center.refresh_recovery();
                    }
                    this.invalidate_wallet_routes(cx);
                    if !in_wallets {
                        this.trigger_cloud_vault_scan(true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
