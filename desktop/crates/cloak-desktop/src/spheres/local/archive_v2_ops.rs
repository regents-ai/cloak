//! Off-UI-thread export, inspect & selective restore orchestration for `.cloaklibrary` v1/v2 (#3).

use std::path::PathBuf;

use cloak_core::credentials::WalletSigningKey as SecretBuf;
use cloak_desktop_service::{ArchiveRestoreSelection, DesktopService};
use gpui_kit::component::input::InputState;
use gpui_kit::*;

use crate::spheres::local::state::{LocalUiState, local_ui_entity};
use crate::workspace::WorkspaceWindow;

async fn run_blocking_archive<T: Send + 'static>(
    service: DesktopService,
    interrupted: &'static str,
    work: impl FnOnce(DesktopService) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let handle = service.runtime_bridge().handle();
    handle
        .spawn_blocking(move || work(service))
        .await
        .map_err(|_| interrupted.to_owned())
        .and_then(|r| r)
}

impl WorkspaceWindow {
    fn clear_archive_v2_inputs(&self, window: &mut Window, cx: &mut App) {
        let slots = {
            let ui_ent = local_ui_entity(&self.window_id, cx);
            let ui = ui_ent.read(cx);
            [
                ui.archive_v2_pass_input.clone(),
                ui.archive_v2_confirm_input.clone(),
            ]
        };
        for inp in slots.into_iter().flatten() {
            inp.update(cx, |i, cx| i.set_value("", window, cx));
        }
    }

    fn finish_archive_v2_job(
        &mut self,
        expected_svc_gen: u64,
        captured_gen: u64,
        clear_inputs: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        apply: impl FnOnce(&mut LocalUiState),
    ) -> bool {
        let allowed = self.local_unlocked_generation(cx) == Some(expected_svc_gen);
        let ent = local_ui_entity(&self.window_id, cx);
        if ent.read(cx).archive_v2_gen != captured_gen {
            return false;
        }
        if allowed && clear_inputs {
            self.clear_archive_v2_inputs(window, cx);
        }
        ent.update(cx, |s, ui_cx| {
            s.archive_v2_busy = false;
            if allowed {
                apply(s);
            }
            ui_cx.notify();
        });
        cx.notify();
        allowed
    }

    fn read_archive_v2_pass_inputs(&self, cx: &mut App) -> Option<(String, String)> {
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let cx_ref: &App = cx;
        let ui = ui_ent.read(cx_ref);
        if ui.archive_v2_busy {
            return None;
        }
        let read = |slot: &Option<Entity<InputState>>| {
            slot.as_ref()
                .map(|i| i.read(cx_ref).value().to_string())
                .unwrap_or_default()
        };
        Some((
            read(&ui.archive_v2_pass_input),
            read(&ui.archive_v2_confirm_input),
        ))
    }

    fn begin_archive_v2_job(&self, clear_preview: bool, cx: &mut Context<Self>) -> u64 {
        let job_gen = local_ui_entity(&self.window_id, cx).update(cx, |s, ui_cx| {
            s.archive_v2_gen = s.archive_v2_gen.saturating_add(1);
            s.archive_v2_busy = true;
            s.archive_v2_error = None;
            if clear_preview {
                s.archive_v2_notice = None;
                s.archive_v2_preview = None;
                s.archive_v2_verified_pass = None;
            }
            ui_cx.notify();
            s.archive_v2_gen
        });
        cx.notify();
        job_gen
    }

    pub(super) fn cancel_archive_v2_preview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_archive_v2_inputs(window, cx);
        local_ui_entity(&self.window_id, cx).update(cx, |s, ui_cx| {
            s.archive_v2_gen = s.archive_v2_gen.saturating_add(1);
            s.archive_v2_busy = false;
            s.archive_v2_preview = None;
            s.archive_v2_selection = ArchiveRestoreSelection::default();
            s.archive_v2_verified_pass = None;
            s.archive_v2_error = None;
            ui_cx.notify();
        });
        cx.notify();
    }

    pub(super) fn pick_archive_collection_dest(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(expected_svc_gen) = self.local_action_generation(cx) else {
            return;
        };
        let captured_gen = local_ui_entity(&self.window_id, cx).read(cx).archive_v2_gen;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose parent folder for restored documents".into()),
        });
        cx.spawn_in(window, async move |weak, cx| {
            let res = picker.await;
            let _ = weak.update_in(cx, |this, _, cx| {
                if this.local_unlocked_generation(cx) != Some(expected_svc_gen) {
                    return;
                }
                if let Ok(Ok(Some(mut paths))) = res
                    && let Some(dir) = paths.pop()
                {
                    this.update_local_ui(cx, |s| {
                        if s.archive_v2_gen == captured_gen {
                            s.archive_v2_selection.collection_parent_dir = Some(dir);
                        }
                    });
                }
            });
        })
        .detach();
    }

    pub(super) fn trigger_archive_v2_export(
        &mut self,
        include_folder: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(expected_svc_gen) = self.local_action_generation(cx) else {
            return;
        };
        let Some((pass, confirm)) = self.read_archive_v2_pass_inputs(cx) else {
            return;
        };
        if pass.chars().count() < 12 || pass != confirm {
            self.update_local_ui(cx, |s| {
                s.archive_v2_error =
                    Some("Use a matching passphrase of at least 12 characters to export.".into());
            });
            return;
        }
        let pass = SecretBuf::new(pass);
        let save_prompt =
            cx.prompt_for_new_path(&self.service.data_dir(), Some("Cloak Backup.cloaklibrary"));
        let captured_gen = self.begin_archive_v2_job(false, cx);
        let service = self.service.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let chosen = match save_prompt.await {
                Ok(Ok(Some(mut path))) => {
                    if !path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("cloaklibrary"))
                    {
                        path.as_mut_os_string().push(".cloaklibrary");
                    }
                    Some(path)
                }
                _ => None,
            };
            let outcome = match chosen {
                None => Ok(None),
                Some(path) => run_blocking_archive(
                    service,
                    "Backup export was interrupted. Try again.",
                    move |svc| {
                        svc.export_full_library_archive(&path, &pass, include_folder.as_deref())
                    },
                )
                .await
                .map(Some),
            };
            let _ = weak.update_in(cx, |this, window, cx| {
                let clear = matches!(outcome, Ok(Some(_)));
                this.finish_archive_v2_job(
                    expected_svc_gen,
                    captured_gen,
                    clear,
                    window,
                    cx,
                    |s| match outcome {
                        Ok(Some(msg)) => {
                            s.archive_v2_notice = Some(msg.clone());
                            s.status_notice = Some(msg);
                        }
                        Ok(None) => {}
                        Err(err) => s.archive_v2_error = Some(err),
                    },
                );
            });
        })
        .detach();
    }

    pub(super) fn trigger_archive_v2_inspect(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(expected_svc_gen) = self.local_action_generation(cx) else {
            return;
        };
        let Some((pass, _)) = self.read_archive_v2_pass_inputs(cx) else {
            return;
        };
        if pass.is_empty() {
            self.update_local_ui(cx, |s| {
                s.archive_v2_error = Some("Enter the archive passphrase first.".into());
            });
            return;
        }
        let pass = SecretBuf::new(pass);
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose an encrypted .cloaklibrary backup".into()),
        });
        let captured_gen = self.begin_archive_v2_job(false, cx);
        let service = self.service.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let chosen = match picker.await {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                _ => None,
            };
            let outcome = match chosen {
                None => Ok(None),
                Some(path) => run_blocking_archive(
                    service,
                    "Backup inspection was interrupted. Try again.",
                    move |svc| Ok((svc.inspect_library_archive(&path, &pass)?, pass)),
                )
                .await
                .map(Some),
            };
            let _ = weak.update_in(cx, |this, window, cx| {
                this.finish_archive_v2_job(
                    expected_svc_gen,
                    captured_gen,
                    false,
                    window,
                    cx,
                    |s| match outcome {
                        Ok(Some((preview, verified_pass))) => {
                            s.archive_v2_selection =
                                ArchiveRestoreSelection::from_preview(&preview);
                            s.archive_v2_preview = Some(preview);
                            s.archive_v2_verified_pass = Some(verified_pass);
                            s.archive_v2_notice = None;
                            s.archive_v2_restored_folder = None;
                            s.archive_v2_error = None;
                        }
                        Ok(None) => {}
                        Err(err) => {
                            s.archive_v2_preview = None;
                            s.archive_v2_selection = ArchiveRestoreSelection::default();
                            s.archive_v2_verified_pass = None;
                            s.archive_v2_notice = None;
                            s.archive_v2_restored_folder = None;
                            s.archive_v2_error = Some(err);
                        }
                    },
                );
            });
        })
        .detach();
    }

    pub(super) fn trigger_archive_v2_restore(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(expected_svc_gen) = self.local_action_generation(cx) else {
            return;
        };
        let req = {
            let ui_ent = local_ui_entity(&self.window_id, cx);
            let cx_ref: &App = cx;
            let ui = ui_ent.read(cx_ref);
            if ui.archive_v2_busy {
                return;
            }
            let Some(preview) = ui.archive_v2_preview.as_ref() else {
                return;
            };
            let pass_opt = ui
                .archive_v2_verified_pass
                .as_ref()
                .map(|p| SecretBuf::new(p.as_str().to_owned()))
                .or_else(|| {
                    ui.archive_v2_pass_input
                        .as_ref()
                        .map(|i| i.read(cx_ref).value().to_string())
                        .filter(|p| !p.is_empty())
                        .map(SecretBuf::new)
                });
            pass_opt.map(|pass| {
                (
                    preview.archive_path.clone(),
                    ui.archive_v2_selection.clone(),
                    pass,
                )
            })
        };
        let Some((path, selection, pass)) = req else {
            self.update_local_ui(cx, |s| {
                s.archive_v2_error = Some("Enter the archive passphrase first.".into());
            });
            return;
        };
        let captured_gen = self.begin_archive_v2_job(false, cx);
        let service = self.service.clone();
        cx.spawn_in(window, async move |weak, cx| {
            let outcome = run_blocking_archive(
                service,
                "Backup restore was interrupted. Try again.",
                move |svc| svc.restore_library_archive(&path, &pass, &selection),
            )
            .await;

            let _ = weak.update_in(cx, |this, window, cx| {
                let (mut ref_profile, mut ref_inbox, mut ref_snaps) = (false, false, false);
                let clear = outcome.is_ok();
                if this.finish_archive_v2_job(
                    expected_svc_gen,
                    captured_gen,
                    clear,
                    window,
                    cx,
                    |s| match outcome {
                        Ok(out) => {
                            s.archive_v2_preview = None;
                            s.archive_v2_selection = ArchiveRestoreSelection::default();
                            s.archive_v2_verified_pass = None;
                            s.archive_v2_error = None;
                            s.archive_v2_notice = Some(out.summary.clone());
                            s.archive_v2_restored_folder = out.restored_folder;
                            s.status_notice = Some(out.summary);
                            if out.restored_memory {
                                s.memory = None;
                            }
                            if out.restored_recipes {
                                s.recipes_loaded = false;
                            }
                            ref_profile = out.restored_profile;
                            ref_inbox = out.restored_inbox;
                            ref_snaps = out.safety_snapshot_id.is_some();
                        }
                        Err(err) => {
                            s.archive_v2_error = Some(err);
                            s.memory = None;
                            s.recipes_loaded = false;
                            ref_profile = true;
                            ref_inbox = true;
                            ref_snaps = true;
                        }
                    },
                ) {
                    if ref_profile {
                        this.refresh_preferences_store(cx);
                    }
                    if ref_inbox {
                        this.sync_private_inbox_from_disk(true, cx);
                    }
                    if ref_snaps {
                        this.sync_snapshots_from_disk(true, cx);
                    }
                }
            });
        })
        .detach();
    }
}
