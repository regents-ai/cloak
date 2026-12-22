//! Wallet backup, seed creation, and restore choices.

use super::*;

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
        let evm_ready = st.wallet_sidecar_ready();
        let zc_ready = st.runtime.zcash_pack_installed
            || self.is_runtime_pack_verified("anon_funds_zcash", cx);
        let evm_unavail = if probing {
            Some("Checking wallet…")
        } else if !evm_ready {
            Some(
                st.runtime
                    .all
                    .wallet_sidecar
                    .as_ref()
                    .map(|s| s.detail.as_str())
                    .unwrap_or("Wallet unavailable. Refresh to check again."),
            )
        } else {
            None
        };
        let zc_unavail = if probing {
            Some("Checking Zcash wallet…")
        } else if !zc_ready {
            Some(
                st.runtime
                    .all
                    .zcash_sidecar
                    .as_ref()
                    .map(|s| s.detail.as_str())
                    .unwrap_or("Install and verify the Zcash pack, then refresh."),
            )
        } else {
            None
        };
        let gated = off || st.recovery.busy_gen.is_some() || preview;
        let export_btn = |id: &'static str,
                          lbl: &'static str,
                          style: Btn,
                          zc: bool,
                          extra_dis: bool,
                          cx: &mut Context<Self>| {
            Btn::view(
                id,
                lbl,
                style,
                gated || extra_dis,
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
                    let p = Format::pick(
                        zc,
                        "Confirm it is you to export an encrypted 0600 Zcash recovery backup.",
                        "Confirm it is you to export an encrypted 0600 .cloakvault backup.",
                    );
                    t.run_seed_job(p, false, SeedJob::Export { zcash: zc, pass }, cx);
                },
                cx,
            )
        };
        let exp_evm = export_btn(
            "pf-vault-export",
            "Export .cloakvault (0600)",
            Btn::Primary,
            false,
            false,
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
                    false,
                    SeedJob::Restore {
                        path: PathBuf::from(raw),
                        pass,
                    },
                    cx,
                );
            },
            cx,
        );
        let exp_zc = export_btn(
            "pf-seed-zcash-export",
            "Export .cloakzcash",
            Btn::Ghost,
            true,
            !zc_ready,
            cx,
        );
        let bars = choice_bar(
            "pf-seed-evm-chain",
            st.recovery.evm_chain_id,
            &[
                (11_155_111, "Sepolia (Testnet)"),
                (1, "Ethereum"),
                (8_453, "Base"),
            ],
            &self.window_id,
            PrivateFundsUiState::select_import_chain,
            cx,
        );
        let mut p = FormPageBuilder::new("private-seed-modal-body")
            .gap(10.)
            .banner(
                NoticeTone::SecurityOrange,
                "Fresh OS Owner Presence & Zero Plaintext Disk Storage",
                Some(
                    "Every seed creation, import, and encrypted backup export requires fresh \
                     Owner Presence. Revealed seeds stay strictly in volatile RAM and wipe on \
                     close, lock, or rail switch."
                        .into(),
                ),
                cx,
            )
            .when_some(st.recovery.status_note.clone(), |p, note| {
                p.banner(
                    NoticeTone::InfoBlue,
                    "Vault & Seed Status",
                    Some(note.into()),
                    cx,
                )
            })
            .child(bars);
        if let Some(inp) = st.inputs.as_ref() {
            if st.pending_modal_focus {
                let fields = [inp.seed_import.clone(), inp.vault_passphrase.clone()];
                p = p.child(WindowStore::mount_hook(move |w, cx| {
                    for f in fields {
                        f.update(cx, |i, cx| i.set_masked(true, w, cx));
                    }
                }));
            }
            p = p
                .field_strip([UiSurface::masked_input(
                    "pf-seed-import-input",
                    &inp.seed_import,
                    false,
                )
                .into_any_element()])
                .field_strip([
                    UiSurface::masked_input(
                        "pf-vault-passphrase-input",
                        &inp.vault_passphrase,
                        false,
                    )
                    .into_any_element(),
                    flex_in("pf-vault-path-input", 180., &inp.vault_path),
                ]);
        } else {
            p = p.field_strip([self.edit_inputs(
                "pf-seed-init-inputs",
                "Open Recovery Input Fields…",
                cx,
            )]);
        }
        let zc_exp_sub = if zc_ready {
            "Exports an encrypted .cloakzcash recovery file via cloak-zcash-wallet using the passphrase above."
        } else {
            zc_unavail.unwrap_or("Verify the Zcash pack before exporting.")
        };
        let mut group = p
            .bare_section("private-seed-recovery-group", cx)
            .row(self.seed_section_row(st, false, (gated, tor, off), evm_unavail, cx))
            .row(self.seed_section_row(st, true, (gated, tor, off), zc_unavail, cx));
        if !off && !preview && (!evm_ready || !zc_ready) {
            let retry_btn = Btn::view(
                "pf-seed-refresh-status",
                Format::pick(probing, "Checking…", "Refresh Status"),
                Btn::Ghost,
                probing,
                |t: &mut Self, cx| t.refresh_private_rails_runtime_status(cx),
                cx,
            );
            group = group.sub(
                "Wallet Sidecar Readiness",
                "Check wallet and Zcash availability.",
                retry_btn,
                cx,
            );
        }
        group
            .sub(
                "Encrypted .cloakvault Backup (PBKDF2 600k + ChaCha20-Poly1305)",
                "Exports owner-only Encrypted archive · owner only into Cloak's backups folder; zero plaintext secrets.",
                Btn::pair(exp_evm, rst_evm),
                cx,
            )
            .sub("Encrypted 0600 Zcash Recovery Envelope", zc_exp_sub, exp_zc, cx)
            .when_some(st.recovery.last_backup.as_ref(), |p, bkp| {
                p.row(readout_row(
                    "pf-vault-last-backup",
                    "Latest Encrypted 0600 Backup",
                    format!("{} · SHA-256 {}…", bkp.path, bkp.sha256_prefix),
                    Format::plural(bkp.entry_count, "entry", "entries"),
                    cx,
                ))
            })
            .finish(cx)
    }
}
