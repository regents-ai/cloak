//! Local drafts stay in the Settings window. Only explicit actions can copy or export a report.
use super::SettingsAnchor;
use super::engine::{Page, hrow, muted};
use super::schema::{AsyncSlot, SettingsGlobal};
use crate::workspace::WorkspaceWindow;
use cloak_core::{diagnostics::redact_diagnostic_text, scrub_engine::ScrubEngine};
use cloak_ui_kit::{
    ActionBar, BreakUiMode, Btn, ConfirmSheet, CopySecretButton, Format, InputCap, ThemeTokens,
    UiSurface,
};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{ButtonVariant, ButtonVariants as _},
    h_flex,
    input::{Textarea, TextareaState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

const BOARD: &str = "https://regents.sh/patchbay/cloak";
const EMAIL: &str = "build@regents.sh";
const TOTAL_BYTES: usize = 25 * 1024 * 1024;
const WORST_CASE_FEEDBACK: &str = "👩🏽‍💻 Priya · Đặng Thị Ngọc Hân · <script>alert(1)</script> **bold**\n\
    Line two — Contact bartholomew.fitzgerald@northwind-industries-holdings.example.com \
    with sk-ant-api03-secret1234567890abcdef1234567890abcdef";

#[derive(Clone, Default)]
pub(super) struct Draft {
    text: String,
    preview: String,
    hits: usize,
    images: Vec<(String, Arc<Image>)>,
    notice: Option<String>,
}

impl Draft {
    fn edit(&mut self, text: String) {
        self.notice = None;
        let res = ScrubEngine::scrub_text(&text, true, &[]);
        self.hits = res.secret_count + res.entity_count;
        self.preview = redact_diagnostic_text(&res.scrubbed);
        self.text = text;
    }

    fn total(&self) -> usize {
        self.images.iter().map(|(_, i)| i.bytes.len()).sum()
    }

    fn add(&mut self, name: String, image: Image) {
        self.notice = None;
        if self.total() + image.bytes.len() > TOTAL_BYTES {
            self.notice = Some("You can attach up to 25 MB of images in total.".into());
        } else {
            self.images.push((name, Arc::new(image)));
        }
    }

    fn save(&self, parent: &Path, version: &str) -> std::io::Result<PathBuf> {
        let dir = parent.join(format!(
            "Cloak-Feedback-{}",
            chrono::Utc::now().format("%Y%m%d-%H%M%S")
        ));
        cloak_core::storage::reject_symlink_path(&dir)?;
        if dir.try_exists()? {
            return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
        }
        cloak_core::storage::make_owner_only_dir(&dir)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let write = |name: &str, b: &[u8]| {
            cloak_core::storage::write_owner_only_atomically(&dir.join(name), b)
                .map_err(|e| std::io::Error::other(e.to_string()))
        };
        write(
            "feedback.txt",
            format!("Cloak {version}\n\n{}\n", self.preview.trim()).as_bytes(),
        )?;
        for (i, (name, image)) in self.images.iter().enumerate() {
            write(&format!("{}-{name}", i + 1), &image.bytes)?;
        }
        Ok(dir)
    }
}

fn load_images(paths: Vec<PathBuf>, mut rem: usize) -> Result<Vec<(String, Image)>, String> {
    let mut out = Vec::new();
    for path in paths {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let b = cloak_core::storage::read_bounded_regular_file_if_present(
            &path,
            rem as u64,
            "feedback image",
        )
        .map_err(|_| format!("Couldn’t add {name}. Choose images up to 25 MB in total."))?
        .ok_or_else(|| format!("Couldn’t open {name}."))?;
        let fmt = if b.starts_with(b"\x89PNG\r\n\x1a\n") {
            ImageFormat::Png
        } else if b.starts_with(b"\xff\xd8\xff") {
            ImageFormat::Jpeg
        } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
            ImageFormat::Gif
        } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
            ImageFormat::Webp
        } else {
            return Err(format!(
                "Choose a PNG, JPEG, GIF or WebP image instead of {name}."
            ));
        };
        rem -= b.len();
        out.push((name, Image::from_bytes(fmt, b)));
    }
    Ok(out)
}

fn latest_crash(home: &Path) -> std::io::Result<String> {
    use cloak_core::storage::{read_bounded_regular_file_if_present, reject_symlink_path};
    use std::time::{Duration, SystemTime};
    let dir = home.join("Library/Logs/DiagnosticReports");
    reject_symlink_path(&dir)?;
    let none = "No recent Cloak crash report in this profile.";
    if !dir.try_exists()? {
        return Ok(none.into());
    }
    let cutoff = SystemTime::now() - Duration::from_secs(7 * 86_400);
    let scan =
        cloak_desktop_service::domains::host_fs_ops::scan_project_files_bounded(&dir, &[], 512, 1);
    if let Some(err) = scan.error {
        return Err(std::io::Error::other(err));
    }
    let mut latest = None;
    for entry in scan.entries.into_iter().filter(|e| !e.is_dir) {
        let n = entry.name.to_ascii_lowercase();
        if (n.starts_with("regentscloak") || n.starts_with("cloak-"))
            && (n.ends_with(".ips") || n.ends_with(".crash"))
        {
            let p = dir.join(&entry.name);
            if let Some((t, _)) = cloak_core::file_stamp(&p)
                && t >= cutoff
                && latest.as_ref().is_none_or(|(last, _)| t > *last)
            {
                latest = Some((t, p));
            }
        }
    }
    let Some((_, path)) = latest else {
        return Ok(none.into());
    };
    let bytes = read_bounded_regular_file_if_present(&path, 1024 * 1024, "crash report")?
        .filter(|d| !d.is_empty())
        .ok_or(std::io::ErrorKind::InvalidData)?;
    Ok(format!(
        "Latest Cloak crash report · {} bytes. Contents hidden.",
        bytes.len()
    ))
}

async fn simulate_feedback(client: Arc<dyn http_client::HttpClient>, text: String) -> String {
    use smol::io::AsyncReadExt;
    let body = http_client::Json(serde_json::json!({ "message": text }));
    let mut b = Vec::new();
    if let Ok(r) = client.post_json("/api/feedback", body.into()).await
        && r.status().is_success()
        && r.into_body().take(4096).read_to_end(&mut b).await.is_ok()
        && serde_json::from_slice::<serde_json::Value>(&b).is_ok_and(|v| v["ok"] == true)
    {
        "Simulation succeeded. Nothing was sent.".into()
    } else {
        "Simulation failed. Try again.".into()
    }
}

impl WorkspaceWindow {
    fn feedback_draft<'a>(&self, cx: &'a mut App) -> &'a Draft {
        &self.settings_entry(cx).0.feedback
    }

    fn feedback_result(
        &self,
        result: impl Future<Output = String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.update_settings_ui(cx, |s| s.status_banner = None);
        self.spawn_settings_bg_guarded(
            AsyncSlot::Feedback,
            true,
            result,
            |ws, msg, cx| {
                if ws.primary_settings_action_allowed(cx) {
                    ws.update_settings_ui(cx, |s| s.status_banner = Some(msg));
                }
            },
            cx,
        );
    }

    pub(super) fn render_tab_feedback(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (st, prefs) = self.settings_entry(cx);
        let (tips, sections, status) = (
            prefs.show_agent_tooltips,
            st.sections.clone(),
            st.status_banner.clone(),
        );
        let preview = self.is_any_break_ui_active(cx);
        let ver = crate::updater::current_bundle_identity(cx).short_version;
        let agent = format!(
            "Help me prepare feedback on Cloak {ver} for {BOARD}. Ask what I was doing, what happened and what I expected. \
             Leave out keys, passwords, wallet addresses and chat text. Show me the draft before posting."
        );
        let board = UiSurface::row_wrap()
            .gap_1()
            .child(CopySecretButton::plain(
                "fb-board-copy",
                "Copy Board URL",
                "Copy Board URL",
                BOARD.into(),
                preview,
            ))
            .child(
                CopySecretButton::view_plain(
                    "fb-agent-copy",
                    "Agent copy",
                    agent,
                    preview,
                    |t, cx| {
                        t.update_settings_ui(cx, |s| {
                            s.status_banner = Some("Copied the feedback prompt.".into())
                        })
                    },
                    cx,
                )
                .with_variant(ButtonVariant::Default),
            )
            .child(
                self.s_link("fb-link-patchbay", "Open Patchbay…", BOARD, cx)
                    .primary(),
            );
        let email = UiSurface::row_wrap()
            .gap_1()
            .child(CopySecretButton::plain(
                "fb-email-copy",
                "Copy Email",
                "Copy Email",
                EMAIL.into(),
                preview,
            ))
            .child(self.s_btn(
                "fb-email",
                "Email…",
                preview,
                |_, _, cx| cx.open_url("mailto:build@regents.sh?subject=Cloak%20Feedback"),
                cx,
            ));
        let crash = self.service.is_fixture_mode().then(|| {
            self.s_btn(
                "settings-check-crash",
                "Check Crash Report",
                preview,
                |t, _, cx| {
                    let h = t.service.disposable_apps_home();
                    t.feedback_result(
                        async move {
                            latest_crash(&h).unwrap_or_else(|_| {
                                "Couldn’t read the crash report. Try again.".into()
                            })
                        },
                        cx,
                    );
                },
                cx,
            )
        });
        let diag = h_flex()
            .id("diagnostic-actions")
            .gap_2()
            .flex_wrap()
            .role(Role::Group)
            .when_some(status, |r, t| r.aria_description(t))
            .test_support()
            .children(crash)
            .child(
                self.s_btn(
                    "settings-gen-diagnostics",
                    "Create Report…",
                    false,
                    |t, w, cx| t.open_diagnostic_report(w, cx),
                    cx,
                )
                .small(),
            );
        let open_btn = self
            .s_btn(
                "settings-feedback-open",
                "Open Form…",
                false,
                |t, w, cx| t.open_feedback_form(w, cx),
                cx,
            )
            .primary()
            .small();
        let mut p = Page::plain(self, "settings-pane-feedback", sections, narrow, tips, cx);
        p.sec(
            "settings-group-feedback-form",
            "",
            Some(SettingsAnchor::Feedback),
        );
        p.row("Feedback & Bug Report", "Write feedback and attach images up to 25 MB. Review the scrubbed text before sharing.", open_btn);
        p.sec("settings-group-reports", "Diagnostics", None);
        p.spec(
            &cloak_core::ui_settings_spec::SETTING_DIAGNOSTIC_REPORT,
            true,
            false,
            diag,
        );
        p.sec("settings-group-feedback-links", "Contact", None);
        p.row(
            "Post on regents.sh/patchbay board",
            "regents.sh/patchbay/cloak",
            board,
        );
        p.row("Email", EMAIL, email);
        let x_link = p.link("fb-link-x", "Open…", "https://x.com/regents_sh");
        p.row("X", "x.com/regents_sh", x_link);
        let gh_link = p.link(
            "fb-link-github",
            "Open…",
            "https://github.com/regents-ai/cloak",
        );
        p.row("GitHub", "github.com/regents-ai/cloak", gh_link);
        let note = "Patchbay, X and GitHub are public. Leave out keys, recovery phrases, wallet addresses and chats.";
        let footer = muted(11., note, p.cx).px(px(10.)).line_height(px(14.));
        p.free(footer);
        p.finish()
    }

    fn pick_feedback_files(&self, save: bool, cx: &mut Context<Self>) {
        let (my_gen, _) = SettingsGlobal::bump_slot(
            &self.window_id,
            &self.service.db_path(),
            AsyncSlot::Feedback,
            true,
            cx,
        );
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !save,
            directories: save,
            multiple: !save,
            prompt: Some(Format::pick(save, "Save Package", "Attach Images").into()),
        });
        cx.spawn(async move |owner, cx| {
            let Some(paths) = picked
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .filter(|p| !p.is_empty())
            else {
                let _ = owner.update(cx, |ws, cx| {
                    SettingsGlobal::finish_slot_if_current(
                        &ws.window_id,
                        AsyncSlot::Feedback,
                        my_gen,
                        cx,
                    );
                });
                return;
            };
            let folder = paths[0].clone();
            let Ok(Some((draft, ver))) = owner.update(cx, |ws, cx| {
                (SettingsGlobal::slot_gen(&ws.window_id, AsyncSlot::Feedback, cx) == Some(my_gen)
                    && ws.primary_settings_action_allowed(cx))
                .then(|| {
                    (
                        ws.feedback_draft(cx).clone(),
                        crate::updater::current_bundle_identity(cx).short_version,
                    )
                })
            }) else {
                return;
            };
            let res = cx
                .background_executor()
                .spawn(async move {
                    if save {
                        draft
                            .save(&folder, &ver)
                            .map(|_| Vec::new())
                            .map_err(|e| format!("Couldn’t save the feedback package. {e}"))
                    } else {
                        load_images(paths, TOTAL_BYTES - draft.total())
                    }
                })
                .await;
            let _ = owner.update(cx, |ws, cx| {
                if SettingsGlobal::finish_slot_if_current(
                    &ws.window_id,
                    AsyncSlot::Feedback,
                    my_gen,
                    cx,
                ) && ws.primary_settings_action_allowed(cx)
                {
                    ws.update_settings_ui(cx, |s| match res {
                        Ok(_) if save => s.feedback.notice = Some("Saved feedback package.".into()),
                        Ok(imgs) => imgs.into_iter().for_each(|(n, i)| s.feedback.add(n, i)),
                        Err(e) => s.feedback.notice = Some(e),
                    });
                }
            });
        })
        .detach();
    }

    fn render_feedback_dialog(
        &self,
        mode: BreakUiMode,
        initial: &str,
        input: &Entity<TextareaState>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, AnyElement) {
        let preview = mode != BreakUiMode::Normal || self.is_any_break_ui_active(cx);
        let draft = if mode != BreakUiMode::Normal {
            let mut sample = Draft::default();
            sample.edit(initial.to_owned());
            sample
        } else {
            self.feedback_draft(cx).clone()
        };
        let empty = draft.preview.trim().is_empty();
        let attach = self.s_btn(
            "settings-feedback-attach",
            "Attach Images…",
            preview,
            |t, _, cx| t.pick_feedback_files(false, cx),
            cx,
        );
        let paste = self.s_btn(
            "settings-feedback-paste",
            "Paste Screenshot",
            preview,
            |t, _, cx| {
                let img = cx.read_from_clipboard().and_then(|item| {
                    item.into_entries().find_map(|e| match e {
                        ClipboardEntry::Image(i) => Some(i),
                        _ => None,
                    })
                });
                t.update_settings_ui(cx, |s| match img {
                    Some(i) => s
                        .feedback
                        .add(format!("screenshot.{}", i.format.extension()), i),
                    None => s.feedback.notice = Some("Copy a screenshot first.".into()),
                });
            },
            cx,
        );
        let sz = UiSurface::quiet(
            format!("{} of 25 MB", Format::bytes(draft.total() as u64)),
            cx,
        )
        .font_features(ThemeTokens::tabular_nums());
        let field = div()
            .id("settings-feedback-input")
            .w_full()
            .flex_shrink_0()
            .child(
                Textarea::new(input)
                    .aria_label("Feedback & Bug Report")
                    .readonly(preview),
            );
        let mut panel = ConfirmSheet::clamped_scroll("settings-report-scroll", window)
            .gap_2()
            .child(field)
            .child(UiSurface::bar().child(attach).child(paste).child(sz));
        for (ix, (name, image)) in draft.images.iter().enumerate() {
            let rm = self
                .s_btn(
                    ("remove-report-image", ix),
                    "Remove",
                    preview,
                    move |t, _, cx| {
                        t.update_settings_ui(cx, |s| {
                            s.feedback.images.remove(ix);
                            s.feedback.notice = None;
                        });
                    },
                    cx,
                )
                .ghost();
            panel = panel.child(
                hrow(8.)
                    .child(
                        img(image.clone())
                            .size(px(40.))
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .child(name.clone()),
                    )
                    .child(rm),
            );
        }
        let title = match draft.hits {
            0 => "Scrubbed preview".to_owned(),
            1 => "Scrubbed preview · 1 match removed".into(),
            n => format!("Scrubbed preview · {n} matches removed"),
        };
        let note = "Review the text before sharing. Images are saved as attached. Nothing is sent automatically.";
        panel = panel
            .when(!empty, |el| {
                let b = UiSurface::inset_text(draft.preview.clone(), false, cx)
                    .id("feedback-scrubbed-preview")
                    .role(Role::Group)
                    .aria_description(draft.preview.clone())
                    .test_support()
                    .flex_shrink_0()
                    .text_sm()
                    .bg(cx.theme().secondary);
                el.child(UiSurface::heading_xs(title)).child(b)
            })
            .child(UiSurface::quiet(note, cx).w_full())
            .when_some(draft.notice, |el, msg| el.child(div().text_xs().child(msg)));
        let pilot = self.service.is_fixture_mode();
        let submit = pilot.then(|| {
            let msg = draft.preview.clone();
            self.s_btn(
                "settings-feedback-simulate",
                "Simulate Text Submission",
                empty || preview,
                move |t, w, cx| {
                    w.close_dialog(cx);
                    t.feedback_result(simulate_feedback(cx.http_client(), msg.clone()), cx);
                },
                cx,
            )
        });
        let copy_sc = CopySecretButton::view_plain(
            "settings-feedback-copy-scrubbed",
            "Copy Scrubbed",
            draft.preview,
            empty || preview,
            |t, cx| {
                t.update_settings_ui(cx, |s| {
                    s.feedback.notice = Some("Copied scrubbed feedback.".into())
                })
            },
            cx,
        )
        .with_variant(ButtonVariant::Default);
        let export = self.s_btn(
            "settings-feedback-export",
            "Save Package…",
            preview || (empty && draft.images.is_empty()),
            |t, _, cx| t.pick_feedback_files(true, cx),
            cx,
        );
        let done = Btn::act(
            "settings-feedback-done",
            Format::pick(pilot, "Cancel", "Done"),
            Btn::Primary,
            |_, w, cx| w.close_dialog(cx),
        )
        .small();
        let mut bar = ActionBar::new("settings-feedback-actions")
            .secondary(copy_sc)
            .secondary(export)
            .primary(done);
        if let Some(sub) = submit {
            bar = bar.secondary(sub);
        }
        (panel.into_any_element(), bar.render(cx).into_any_element())
    }

    fn open_feedback_form(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self.break_ui_mode(cx);
        let initial = match mode {
            BreakUiMode::WorstCase | BreakUiMode::Huge => WORST_CASE_FEEDBACK.to_owned(),
            BreakUiMode::One => "Single-line feedback check.".to_owned(),
            BreakUiMode::Empty => String::new(),
            BreakUiMode::Normal => self.feedback_draft(cx).text.clone(),
        };
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .soft_wrap(true)
                .rows(4)
                .placeholder("Describe what happened and what you expected…")
        });
        input.update(cx, |s, cx| s.set_value(initial.clone(), window, cx));
        let (owner, editor) = (cx.weak_entity(), input.downgrade());
        let (sub, _) = InputCap::cap_textarea(&input, 4000, window, cx, move |rej, cx| {
            if let Some(inp) = editor.upgrade() {
                let text = inp.read(cx).value().to_string();
                let _ = owner.update(cx, |ws, cx| {
                    ws.update_settings_ui(cx, |s| {
                        s.feedback.edit(text);
                        if rej {
                            s.feedback.notice =
                                Some("Keep your report under 4,000 characters.".into());
                        }
                    })
                });
            }
        });
        sub.detach();
        let focus = input.focus_handle(cx);
        self.open_settings_dialog(
            "Feedback & Bug Report",
            532.,
            true,
            window,
            cx,
            move |ws, w, cx| ws.render_feedback_dialog(mode, &initial, &input, w, cx),
        );
        window.defer(cx, move |w, cx| w.focus(&focus, cx));
    }
}
