//! Local drafts stay in the Settings window. Only explicit actions can copy or export a report.
use super::SettingsAnchor;
use super::engine::muted;
use super::schema::{AsyncSlot, SettingsGlobal};
use crate::workspace::WorkspaceWindow;
use cloak_core::{diagnostics::redact_diagnostic_text, scrub_engine::ScrubEngine};
use cloak_ui_kit::{
    BreakUiMode, Btn, ConfirmSheet, CopySecretButton, Format, ThemeTokens, UiSurface,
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
const WORST_CASE_FEEDBACK: &str = concat!(
    "👩🏽‍💻 Priya · Đặng Thị Ngọc Hân · <script>alert(1)</script> **bold**\nLine two — ",
    "Contact bartholomew.fitzgerald@northwind-industries-holdings.example.com ",
    "with sk-ant-api03-secret1234567890abcdef1234567890abcdef"
);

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
        self.images.iter().map(|(_, img)| img.bytes.len()).sum()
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
        std::fs::create_dir(&dir)?;
        let write = |name: &str, bytes: &[u8]| {
            cloak_core::storage::write_owner_only_atomically(&dir.join(name), bytes)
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
        let bytes = cloak_core::storage::read_bounded_regular_file_if_present(
            &path,
            rem as u64,
            "feedback image",
        )
        .map_err(|_| format!("Couldn’t add {name}. Choose images up to 25 MB in total."))?
        .ok_or_else(|| format!("Couldn’t open {name}."))?;
        let fmt = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            ImageFormat::Png
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            ImageFormat::Jpeg
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            ImageFormat::Gif
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            ImageFormat::Webp
        } else {
            return Err(format!(
                "Choose a PNG, JPEG, GIF or WebP image instead of {name}."
            ));
        };
        rem -= bytes.len();
        out.push((name, Image::from_bytes(fmt, bytes)));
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
    let mut latest = None;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if (name.starts_with("regentscloak") || name.starts_with("cloak-"))
            && (name.ends_with(".ips") || name.ends_with(".crash"))
        {
            let time = entry.metadata()?.modified()?;
            if time >= cutoff && latest.as_ref().is_none_or(|(last, _)| time > *last) {
                latest = Some((time, entry.path()));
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
    let mut bytes = Vec::new();
    if let Ok(resp) = client.post_json("/api/feedback", body.into()).await
        && resp.status().is_success()
        && resp
            .into_body()
            .take(4096)
            .read_to_end(&mut bytes)
            .await
            .is_ok()
        && serde_json::from_slice::<serde_json::Value>(&bytes).is_ok_and(|v| v["ok"] == true)
    {
        "Simulation succeeded. Nothing was sent.".into()
    } else {
        "Simulation failed. Try again.".into()
    }
}

impl WorkspaceWindow {
    fn feedback_draft<'a>(&self, cx: &'a mut App) -> &'a Draft {
        &self.settings_entry(cx).0.d.feedback
    }

    fn feedback_result(
        &self,
        result: impl Future<Output = String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.update_settings_ui(cx, |s| s.d.status_banner = None);
        self.spawn_settings_bg_guarded(
            AsyncSlot::Feedback,
            true,
            result,
            |ws, msg, cx| {
                if ws.primary_settings_action_allowed(cx) {
                    ws.update_settings_ui(cx, |s| s.d.status_banner = Some(msg));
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
        let show_agent_tooltips = prefs.show_agent_tooltips;
        let (sections, status) = (st.d.sections.clone(), st.d.status_banner.clone());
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
                            s.d.status_banner = Some("Copied the feedback prompt.".into())
                        });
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
                |_, _, cx| {
                    cx.open_url("mailto:build@regents.sh?subject=Cloak%20Feedback");
                },
                cx,
            ));
        let crash = self.service.is_fixture_mode().then(|| {
            self.s_btn(
                "settings-check-crash",
                "Check Crash Report",
                preview,
                |t, _, cx| {
                    let home = t.service.disposable_apps_home();
                    let err = "Couldn’t read the crash report. Try again.";
                    t.feedback_result(
                        async move { latest_crash(&home).unwrap_or_else(|_| err.into()) },
                        cx,
                    );
                },
                cx,
            )
        });
        let diag_btn = self
            .s_btn(
                "settings-gen-diagnostics",
                "Create Report…",
                false,
                |t, w, cx| t.open_diagnostic_report(w, cx),
                cx,
            )
            .small();
        let diag = h_flex()
            .id("diagnostic-actions")
            .gap_2()
            .flex_wrap()
            .role(Role::Group)
            .when_some(status, |r, text| r.aria_description(text))
            .test_support()
            .children(crash)
            .child(diag_btn);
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
        let pub_note = "Patchbay, X and GitHub are public. Leave out keys, recovery phrases, wallet addresses and chats.";

        let mut p = self.page_builder(narrow, sections, cx);
        p.bare_at("settings-group-feedback-form", SettingsAnchor::Feedback);
        p.row("Feedback & Bug Report", "Write feedback and attach images up to 25 MB. Review the scrubbed text before sharing.", open_btn);
        p.sec("settings-group-reports", "Diagnostics");
        p.spec_info(
            &cloak_core::ui_settings_spec::SETTING_DIAGNOSTIC_REPORT,
            true,
            false,
            show_agent_tooltips,
            diag,
        );
        p.sec("settings-group-feedback-links", "Contact");
        p.row(
            "Post on regents.sh/patchbay board",
            "regents.sh/patchbay/cloak",
            board,
        );
        p.row("Email", EMAIL, email);
        for (title, sub, id, url) in [
            (
                "X",
                "x.com/regents_sh",
                "fb-link-x",
                "https://x.com/regents_sh",
            ),
            (
                "GitHub",
                "github.com/regents-ai/cloak",
                "fb-link-github",
                "https://github.com/regents-ai/cloak",
            ),
        ] {
            let b = p.link(id, "Open…", url);
            p.row(title, sub, b);
        }
        let note_el = muted(11., pub_note, p.cx).px(px(10.)).line_height(px(14.));
        p.standalone(note_el);
        p.finish("settings-pane-feedback")
    }

    fn pick_feedback_files(&self, save: bool, cx: &mut Context<Self>) {
        let db = self.service.db_path();
        let (my_gen, _) =
            SettingsGlobal::bump_slot(&self.window_id, &db, AsyncSlot::Feedback, true, cx);
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !save,
            directories: save,
            multiple: !save,
            prompt: Some(
                if save {
                    "Save Package"
                } else {
                    "Attach Images"
                }
                .into(),
            ),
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
                        Ok(_) if save => {
                            s.d.feedback.notice = Some("Saved feedback package.".into())
                        }
                        Ok(imgs) => imgs.into_iter().for_each(|(n, i)| s.d.feedback.add(n, i)),
                        Err(e) => s.d.feedback.notice = Some(e),
                    });
                }
            });
        })
        .detach();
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
        let (sub, _) =
            cloak_ui_kit::InputCap::cap_textarea(&input, 4000, window, cx, move |rej, cx| {
                if let Some(inp) = editor.upgrade() {
                    let text = inp.read(cx).value().to_string();
                    let _ = owner.update(cx, |ws, cx| {
                        ws.update_settings_ui(cx, |s| {
                            s.d.feedback.edit(text);
                            if rej {
                                s.d.feedback.notice =
                                    Some("Keep your report under 4,000 characters.".into());
                            }
                        })
                    });
                }
            });
        sub.detach();
        let (owner, focus) = (cx.weak_entity(), input.focus_handle(cx));
        window.open_dialog(cx, move |dialog, window, cx| {
            let Some(owner) = owner.upgrade() else { return dialog };
            owner.update(cx, |ws, cx| {
                let preview = mode != BreakUiMode::Normal || ws.is_any_break_ui_active(cx);
                let draft = if mode != BreakUiMode::Normal {
                    let mut sample = Draft::default();
                    sample.edit(initial.clone());
                    sample
                } else {
                    ws.feedback_draft(cx).clone()
                };
                let empty = draft.preview.trim().is_empty();
                let attach = ws.s_btn(
                    "settings-feedback-attach",
                    "Attach Images…",
                    preview,
                    |t, _, cx| {
                        t.pick_feedback_files(false, cx);
                    },
                    cx,
                );
                let paste = ws.s_btn(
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
                            Some(i) => {
                                s.d.feedback
                                    .add(format!("screenshot.{}", i.format.extension()), i)
                            }
                            None => s.d.feedback.notice = Some("Copy a screenshot first.".into()),
                        });
                    },
                    cx,
                );
                let sz = UiSurface::quiet(
                    format!("{} of 25 MB", Format::bytes(draft.total() as u64)),
                    cx,
                )
                .font_features(ThemeTokens::tabular_nums());
                let inp_box = div()
                    .id("settings-feedback-input")
                    .w_full()
                    .flex_shrink_0()
                    .child(
                        Textarea::new(&input)
                            .aria_label("Feedback & Bug Report")
                            .readonly(preview),
                    );
                let mut panel = ConfirmSheet::clamped_scroll("settings-report-scroll", window)
                    .gap_2()
                    .child(inp_box)
                    .child(UiSurface::bar().child(attach).child(paste).child(sz));
                for (ix, (name, image)) in draft.images.iter().enumerate() {
                    let rm = ws
                        .s_btn(
                            ("remove-report-image", ix),
                            "Remove",
                            preview,
                            move |t, _, cx| {
                                t.update_settings_ui(cx, |s| {
                                    s.d.feedback.images.remove(ix);
                                    s.d.feedback.notice = None;
                                });
                            },
                            cx,
                        )
                        .ghost();
                    panel = panel.child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_2()
                            .items_center()
                            .child(img(image.clone()).size(px(40.)).object_fit(ObjectFit::Contain))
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
                        let box_el = div()
                            .id("feedback-scrubbed-preview")
                            .role(Role::Group)
                            .aria_description(draft.preview.clone())
                            .test_support()
                            .w_full()
                            .min_w_0()
                            .flex_shrink_0()
                            .text_sm()
                            .rounded(px(ThemeTokens::RADIUS_INPUT))
                            .bg(cx.theme().secondary)
                            .p_2()
                            .child(draft.preview.clone());
                        el.child(UiSurface::heading_xs(title)).child(box_el)
                    })
                    .child(UiSurface::quiet(note, cx).w_full())
                    .when_some(draft.notice, |el, msg| el.child(div().text_xs().child(msg)));
                let pilot = ws.service.is_fixture_mode();
                let submit = pilot.then(|| {
                    let msg = draft.preview.clone();
                    ws.s_btn(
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
                            s.d.feedback.notice = Some("Copied scrubbed feedback.".into())
                        })
                    },
                    cx,
                )
                .with_variant(ButtonVariant::Default);
                let exp_dis = preview || (empty && draft.images.is_empty());
                let export = ws.s_btn(
                    "settings-feedback-export",
                    "Save Package…",
                    exp_dis,
                    |t, _, cx| {
                        t.pick_feedback_files(true, cx);
                    },
                    cx,
                );
                let done_lbl = if pilot { "Cancel" } else { "Done" };
                let done = Btn::act("settings-feedback-done", done_lbl, Btn::Primary, |_, w, cx| {
                    w.close_dialog(cx)
                })
                .small();
                let actions = UiSurface::bar()
                    .justify_end()
                    .child(copy_sc)
                    .child(export)
                    .children(submit)
                    .child(done);
                ConfirmSheet::dialog(dialog, "Feedback & Bug Report", 532.)
                    .child(panel)
                    .footer(actions)
            })
        });
        window.defer(cx, move |w, cx| w.focus(&focus, cx));
    }
}
