//! Wallet backup, seed creation, and restore choices.

use super::*;

const VAULT_BACKUP_SCOPE_COPY: &str = "Save each shared wallet separately as a .cloakseed in Cloud → Wallets → Recovery. \
    Keep your shielded recovery words separately. App connections and payment records stay on this device.";

fn is_backup_attention_note(note: &str) -> bool {
    note.contains("Partial backup")
        || note.contains("Couldn’t read")
        || note.contains("Couldn’t restore")
        || note.contains("Couldn’t check")
        || note.contains("current .cloakseed backup")
        || note.contains("No readable independent")
}

impl WorkspaceWindow {
    pub(super) fn render_seed_recovery_modal(
        &self,
        st: &PrivateFundsUiState,
        tor: bool,
        off: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let preview = self.is_any_break_ui_active(cx);
        let probing = st.runtime.status_gen.is_some();
        let zc = st.active_rail == PrivateFundsRailId::Zcash;
        let ready = if zc {
            st.zcash_ready(self.runtime_pack_status("anon_funds_zcash", cx).as_ref())
        } else {
            st.wallet_sidecar_ready()
        };
        let unavail = if probing {
            Some("Checking wallet…")
        } else if ready {
            None
        } else {
            let (status, hint) = if zc {
                (
                    &st.runtime.all.zcash_sidecar,
                    "Install and verify the Zcash pack, then refresh.",
                )
            } else {
                (
                    &st.runtime.all.wallet_sidecar,
                    "Wallet unavailable. Refresh to check again.",
                )
            };
            Some(status.as_ref().map_or(hint, |s| s.detail.as_str()))
        };
        let gated = off || st.recovery.busy_gen.is_some() || preview;
        let export = Btn::view(
            Format::pick(zc, "pf-seed-zcash-export", "pf-vault-export"),
            Format::pick(zc, "Export .cloakzcash", "Export .cloakvault"),
            Btn::Ghost,
            gated || (zc && !ready),
            move |t: &mut Self, cx| {
                let pass = t.take_secret_draft(|s| &mut s.recovery.passphrase_draft, false, cx);
                if pass.trim().chars().count() < 12 {
                    drop(pass);
                    return t.seed_note(
                        Format::pick(
                            zc,
                            "Enter a passphrase of at least 12 characters for .cloakzcash export.",
                            "Enter a backup passphrase of at least 12 characters first.",
                        ),
                        cx,
                    );
                }
                let prompt = Format::pick(
                    zc,
                    "Export your encrypted Zcash backup.",
                    "Back up independent wallets to .cloakvault. Shared wallets need a separate .cloakseed.",
                );
                t.run_seed_job(prompt, SeedJob::Export { zcash: zc, pass }, cx);
            },
            cx,
        );
        let rst_evm = Btn::view(
            "pf-vault-restore",
            "Restore .cloakvault",
            Btn::Ghost,
            gated,
            |t: &mut Self, cx| {
                let pass = t.take_secret_draft(|s| &mut s.recovery.passphrase_draft, false, cx);
                let raw = with_window_state(cx, &t.window_id, |s| {
                    s.recovery.restore_path_draft.trim().to_owned()
                });
                if raw.is_empty() || pass.trim().is_empty() {
                    drop(pass);
                    return t.seed_note(
                        "Enter both the .cloakvault file path and passphrase above.",
                        cx,
                    );
                }
                t.run_seed_job(
                    "Confirm it is you to decrypt and restore a .cloakvault backup.",
                    SeedJob::Restore {
                        path: PathBuf::from(raw),
                        pass,
                    },
                    cx,
                );
            },
            cx,
        );
        let mut p = FormPageBuilder::new("private-seed-modal-body")
            .gap(10.)
            .banner(
                NoticeTone::SecurityOrange,
                "Keep your recovery words private",
                Some("Save them offline. Cloak hides them when you close this window or lock the app.".into()),
                cx,
            )
            .when_some(st.recovery.status_note.clone(), |p, note| {
                let warn = is_backup_attention_note(&note);
                p.banner(
                    if warn {
                        NoticeTone::SecurityOrange
                    } else {
                        NoticeTone::InfoBlue
                    },
                    if warn {
                        "Backup or restore needs attention"
                    } else {
                        "Vault & Seed Status"
                    },
                    Some(note.into()),
                    cx,
                )
            })
            .bare_section("private-seed-recovery-group", cx);
        if !zc {
            use super::super::rail_panels::{PPV2_NETWORKS, RAILGUN_NETWORKS};

            let options: &[(u64, &str)] = match st.active_rail {
                PrivateFundsRailId::Railgun => &RAILGUN_NETWORKS,
                PrivateFundsRailId::PrivacyPoolsV2 => &PPV2_NETWORKS,
                _ => &[
                    (8_453, "Base"),
                    (1, "Ethereum"),
                    (42_161, "Arbitrum"),
                    (137, "Polygon"),
                    (11_155_111, "Sepolia"),
                ],
            };
            p = p.child(choice_bar(
                "pf-seed-evm-chain",
                st.recovery.evm_chain_id,
                options,
                &self.window_id,
                PrivateFundsUiState::select_import_chain,
                cx,
            ));
        }
        if let Some(inp) = st.inputs.as_ref() {
            if st.pending_modal_focus {
                let fields = [inp.seed_import.clone(), inp.vault_passphrase.clone()];
                p = p.child(WindowStore::mount_hook(move |w, cx| {
                    for f in fields {
                        f.update(cx, |i, cx| i.set_masked(true, w, cx));
                    }
                }));
            }
            if !zc || st.runtime.zcash_unified_address.is_none() {
                p = p.field_strip([UiSurface::masked_input(
                    "pf-seed-import-input",
                    "Recovery phrase",
                    &inp.seed_import,
                    false,
                )
                .into_any_element()]);
            }
        } else {
            p = p.field_strip([self.edit_inputs(
                "pf-seed-init-inputs",
                "Open Recovery Input Fields…",
                cx,
            )]);
        }
        p = p.row(self.seed_section_row(st, zc, (gated, tor, off), unavail, cx));
        if !off && !preview && !ready {
            let retry_btn = Btn::view(
                "pf-seed-refresh-status",
                Format::pick(probing, "Checking…", "Refresh Status"),
                Btn::Ghost,
                probing,
                |t: &mut Self, cx| t.refresh_private_rails_runtime_status(cx),
                cx,
            );
            p = p.row(retry_btn);
        }

        if !zc || st.runtime.zcash_unified_address.is_some() {
            p = p.bare_section("private-wallet-backup-group", cx);
            if let Some(inp) = st.inputs.as_ref() {
                let mut fields = vec![
                    UiSurface::masked_input(
                        "pf-vault-passphrase-input",
                        "Vault passphrase",
                        &inp.vault_passphrase,
                        false,
                    )
                    .into_any_element(),
                ];
                if !zc {
                    fields.push(flex_in("pf-vault-path-input", 180., &inp.vault_path));
                }
                p = p.field_strip(fields);
            }
            p = if zc {
                p.sub(
                    "Zcash backup",
                    "Save an encrypted recovery file for this testnet wallet.",
                    export,
                    cx,
                )
            } else {
                p.sub(
                    "Independent keys · .cloakvault",
                    VAULT_BACKUP_SCOPE_COPY,
                    Btn::pair(export, rst_evm),
                    cx,
                )
            };
        }
        if let Some(bkp) = st.recovery.last_backup.as_ref() {
            let (title, tag) = if bkp.partial {
                (
                    "Last encrypted backup (partial)",
                    format!(
                        "Partial · {}",
                        Format::plural(bkp.entry_count, "entry", "entries")
                    ),
                )
            } else {
                (
                    "Last encrypted backup",
                    Format::plural(bkp.entry_count, "entry", "entries"),
                )
            };
            p = p.row(readout_row(
                "pf-vault-last-backup",
                title,
                format!("{} · SHA-256 {}…", bkp.path, bkp.sha256_prefix),
                tag,
                cx,
            ));
            if (bkp.partial || is_backup_attention_note(&bkp.summary))
                && !st
                    .recovery
                    .status_note
                    .as_deref()
                    .is_some_and(|n| n.starts_with(&bkp.summary))
            {
                let banner_title = if bkp.partial {
                    "Last backup was partial"
                } else {
                    "Last backup needs attention"
                };
                p = p.banner(
                    NoticeTone::SecurityOrange,
                    banner_title,
                    Some(bkp.summary.clone().into()),
                    cx,
                );
            }
        }
        p.finish(cx)
    }
}
