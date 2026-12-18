//! Local drafts stay in the Settings window. Only explicit actions can copy or export a report.
use super::SettingsAnchor;
use super::{
    BtnStyle, SettingsGlobal, group_rows, row, settings_pane, tabs_primary::settings_section,
};
use crate::workspace::WorkspaceWindow;
use cloak_core::{diagnostics::redact_diagnostic_text, scrub_engine::ScrubEngine};
use cloak_ui_kit::{BreakUiMode, LucideIcon, format_bytes, lucide_icon};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogEntrance,
    h_flex,
    input::{Textarea, TextareaState},
    v_flex,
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
        let result = ScrubEngine::scrub_text(&text, true, &[]);
        self.hits = result.secret_count + result.entity_count;
        self.preview = redact_diagnostic_text(&result.scrubbed);
        self.text = text;
    }

    fn total(&self) -> usize {
        self.images.iter().map(|(_, image)| image.bytes.len()).sum()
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

fn load_images(paths: Vec<PathBuf>, mut remaining: usize) -> Result<Vec<(String, Image)>, String> {
    let mut images = Vec::new();
    for path in paths {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let bytes = cloak_core::storage::read_bounded_regular_file_if_present(
            &path,
            remaining as u64,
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
        remaining -= bytes.len();
        images.push((name, Image::from_bytes(fmt, bytes)));
    }
    Ok(images)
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
        .filter(|data| !data.is_empty())
        .ok_or(std::io::ErrorKind::InvalidData)?;
    Ok(format!(
        "Latest Cloak crash report · {} bytes. Contents hidden.",
        bytes.len()
    ))
}

async fn simulate_feedback(client: Arc<dyn http_client::HttpClient>, text: String) -> String {
    use smol::io::AsyncReadExt;

    // No host or scheme. The GPUI test supplies the in-memory transport.
    let body = http_client::Json(serde_json::json!({ "message": text }));
    let mut bytes = Vec::new();
    if let Ok(response) = client.post_json("/api/feedback", body.into()).await
        && response.status().is_success()
        && response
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
        let (state, _) = SettingsGlobal::ensure(&self.window_id, &self.service.db_path(), cx);
        &state.d.feedback
    }

    fn feedback_result(
        &self,
        result: impl Future<Output = String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.update_settings_ui(cx, |s| s.d.status_banner = None);
        let task = cx.background_executor().spawn(result);
        cx.spawn(async move |owner, cx| {
            let message = task.await;
            let _ = owner.update(cx, |ws, cx| {
                if ws.primary_settings_action_allowed(cx) {
                    ws.update_settings_ui(cx, |s| s.d.status_banner = Some(message));
                }
            });
        })
        .detach();
    }

    pub(super) fn render_tab_feedback(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (state, _) = SettingsGlobal::ensure(&self.window_id, &self.service.db_path(), cx);
        let sections = state.d.sections.clone();
        let status = state.d.status_banner.clone();
        let preview = self.is_any_break_ui_active(cx);
        let version = crate::updater::current_bundle_identity(cx).short_version;
        let copy = |id: &'static str, label: &'static str, text: &'static str| {
            Button::new(id)
                .ghost()
                .xsmall()
                .accessibility_label(label)
                .tooltip(label)
                .disabled(preview)
                .child(lucide_icon(LucideIcon::Copy, 13.))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.into()))
                })
        };
        let agent = format!(
            "Help me prepare feedback on Cloak {version} for {BOARD}. Ask what I was doing, what happened and what I expected. \
             Leave out keys, passwords, wallet addresses and chat text. Show me the draft before posting."
        );
        let board = h_flex()
            .min_w_0()
            .gap_1()
            .items_center()
            .flex_wrap()
            .child(copy("fb-board-copy", "Copy Board URL", BOARD))
            .child(self.action_btn(
                "fb-agent-copy",
                "Agent copy",
                BtnStyle::Default,
                preview,
                move |this, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(agent.clone()));
                    this.update_settings_ui(cx, |s| {
                        s.d.status_banner = Some("Copied the feedback prompt.".into())
                    });
                },
                cx,
            ))
            .child(self.settings_link(
                "fb-link-patchbay",
                "Open Patchbay…",
                BOARD,
                BtnStyle::Primary,
                cx,
            ));
        let email = h_flex()
            .gap_1()
            .items_center()
            .child(copy("fb-email-copy", "Copy Email", EMAIL))
            .child(self.action_btn(
                "fb-email",
                "Email…",
                BtnStyle::Default,
                preview,
                |_, _, cx| cx.open_url("mailto:build@regents.sh?subject=Cloak%20Feedback"),
                cx,
            ));
        let crash = self.service.is_fixture_mode().then(|| {
            self.action_btn(
                "settings-check-crash",
                "Check Crash Report",
                BtnStyle::Default,
                preview,
                |this, _, cx| {
                    let home = this.service.disposable_apps_home();
                    this.feedback_result(
                        async move {
                            latest_crash(&home).unwrap_or_else(|_| {
                                "Couldn’t read the crash report. Try again.".into()
                            })
                        },
                        cx,
                    );
                },
                cx,
            )
        });
        settings_pane("settings-pane-feedback")
            .child(sections.mark(SettingsAnchor::Feedback, group_rows("settings-group-feedback-form",[
                row(narrow,"Feedback & Bug Report",
                    "Write feedback and attach images up to 25 MB. Review the scrubbed text before sharing.",
                    self.action_btn("settings-feedback-open","Open Form…",BtnStyle::Primary,false,
                        |this,w,cx|this.open_feedback_form(w,cx),cx).small(),cx)
            ],cx), cx))
            .child(settings_section("settings-group-reports","Diagnostics",None,[
                row(narrow,"Diagnostic Report","Nothing is sent. Read and copy a redacted report before you share it.",
                    h_flex().id("diagnostic-actions").gap_2().flex_wrap()
                        .role(Role::Group).when_some(status, |row, text| row.aria_description(text)).test_support()
                        .children(crash).child(self.action_btn(
                        "settings-gen-diagnostics","Create Report…",BtnStyle::Default,false,
                        |this,w,cx|this.open_diagnostic_report(w,cx),cx).small()),cx)
            ],cx))
            .child(settings_section("settings-group-feedback-links","Contact",None,[
                row(narrow,"Post on regents.sh/patchbay board","regents.sh/patchbay/cloak",board,cx),
                row(narrow,"Email",EMAIL,email,cx),
                row(narrow,"X","x.com/regents_sh",
                    self.settings_link("fb-link-x","Open…","https://x.com/regents_sh",BtnStyle::Default,cx),cx),
                row(narrow,"GitHub","github.com/regents-ai/cloak",
                    self.settings_link("fb-link-github","Open…","https://github.com/regents-ai/cloak",BtnStyle::Default,cx),cx),
            ],cx))
            .child(div().px(px(10.)).text_size(px(11.)).line_height(px(14.)).text_color(cx.theme().muted_foreground)
                .child("Patchbay, X and GitHub are public. Leave out keys, recovery phrases, wallet addresses and chats."))
    }

    fn pick_feedback_files(&self, save: bool, cx: &mut Context<Self>) {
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
            let Some(paths) = picked.await.ok().and_then(Result::ok).flatten() else {
                return;
            };
            let Some(folder) = paths.first().cloned() else {
                return;
            };
            let Ok(Some((draft, version))) = owner.update(cx, |ws, cx| {
                ws.primary_settings_action_allowed(cx).then(|| {
                    (
                        ws.feedback_draft(cx).clone(),
                        crate::updater::current_bundle_identity(cx).short_version,
                    )
                })
            }) else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    if save {
                        draft
                            .save(&folder, &version)
                            .map(|_| Vec::new())
                            .map_err(|e| format!("Couldn’t save the feedback package. {e}"))
                    } else {
                        load_images(paths, TOTAL_BYTES - draft.total())
                    }
                })
                .await;
            let _ = owner.update(cx, |ws, cx| {
                if ws.primary_settings_action_allowed(cx) {
                    ws.update_settings_ui(cx, |s| {
                        let draft = &mut s.d.feedback;
                        match result {
                            Ok(_) if save => draft.notice = Some("Saved feedback package.".into()),
                            Ok(images) => {
                                for (name, image) in images {
                                    draft.add(name, image);
                                }
                            }
                            Err(error) => draft.notice = Some(error),
                        }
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
        let owner = cx.weak_entity();
        let editor = input.downgrade();
        let (sub, _) = cloak_ui_kit::cap_textarea_entity(
            &input,
            4000,
            window,
            cx,
            move |rejected, cx| {
                if let Some(input) = editor.upgrade() {
                    let text = input.read(cx).value().to_string();
                    let _ = owner.update(cx, |ws, cx| {
                        ws.update_settings_ui(cx, |s| {
                            s.d.feedback.edit(text);
                            if rejected {
                                s.d.feedback.notice =
                                    Some("The last edit would exceed 4,000 characters. Your previous text is still here.".into());
                            }
                        })
                    });
                }
            },
        );
        sub.detach();
        let owner = cx.weak_entity();
        let focus = input.focus_handle(cx);
        window.open_dialog(cx,move|dialog,_,cx|{
            let Some(owner)=owner.upgrade() else{return dialog;};
            owner.update(cx,|ws,cx|{
                let preview=mode!=BreakUiMode::Normal || ws.is_any_break_ui_active(cx);
                let draft=if mode!=BreakUiMode::Normal {
                    let mut sample=Draft::default();
                    sample.edit(initial.clone());
                    sample
                } else {
                    ws.feedback_draft(cx).clone()
                };
                let empty=draft.preview.trim().is_empty();
                let size = format_bytes(draft.total() as u64);
                let mut panel=v_flex().id("settings-report-scroll").min_w_0().w_full().gap_2()
                    .flex_shrink_0()
                    .child(div().id("settings-feedback-input").w_full().flex_shrink_0().child(
                        Textarea::new(&input).aria_label("Feedback & Bug Report").readonly(preview)))
                    .when_some(draft.notice,|el,msg|el.child(div().text_xs().child(msg)))
                    .child(h_flex().w_full().gap_2().flex_wrap().items_center()
                        .child(ws.action_btn("settings-feedback-attach","Attach Images…",BtnStyle::Default,preview,
                            |this,_,cx|this.pick_feedback_files(false,cx),cx))
                        .child(ws.action_btn("settings-feedback-paste","Paste Screenshot",BtnStyle::Default,preview,
                            |this,_,cx|{
                                let image=cx.read_from_clipboard().and_then(|item|item.into_entries().find_map(|entry|match entry {
                                    ClipboardEntry::Image(image)=>Some(image),_=>None,
                                }));
                                this.update_settings_ui(cx,|s|match image {
                                    Some(image)=>s.d.feedback.add(format!("screenshot.{}",image.format.extension()),image),
                                    None=>s.d.feedback.notice=Some("Copy a screenshot first.".into()),
                                });
                            },cx))
                        .child(div().text_xs().text_color(cx.theme().muted_foreground)
                            .child(format!("{size} of 25 MB"))));
                for (ix,(name,image)) in draft.images.iter().enumerate(){
                    panel=panel.child(h_flex().w_full().min_w_0().gap_2().items_center()
                        .child(img(image.clone()).size(px(40.)).object_fit(ObjectFit::Contain))
                        .child(div().flex_1().min_w_0().truncate().text_sm().child(name.clone()))
                        .child(ws.action_btn(("remove-report-image",ix),"Remove",BtnStyle::Ghost,preview,
                            move|this,_,cx|this.update_settings_ui(cx,|s|{s.d.feedback.images.remove(ix);s.d.feedback.notice=None;}),cx)));
                }
                let title = match draft.hits {
                    0 => "Scrubbed preview".to_owned(),
                    1 => "Scrubbed preview · 1 match removed".into(),
                    n => format!("Scrubbed preview · {n} matches removed"),
                };
                panel=panel
                    .when(!empty,|el|el.child(div().font_semibold().text_xs().child(title))
                        .child(div().id("feedback-scrubbed-preview")
                            .role(Role::Group).aria_description(draft.preview.clone()).test_support()
                            .w_full().min_w_0().flex_shrink_0().text_sm()
                            .rounded(px(6.)).bg(cx.theme().secondary).p_2().child(draft.preview.clone())))
                    .child(div().w_full().text_xs().text_color(cx.theme().muted_foreground)
                        .child("Review the text before sharing. Images are saved as attached. Nothing is sent automatically."));
                let pilot = ws.service.is_fixture_mode();
                let submit = pilot.then(|| {
                    let message = draft.preview.clone();
                    ws.action_btn(
                        "settings-feedback-simulate",
                        "Simulate Text Submission",
                        BtnStyle::Default,
                        empty || preview,
                        move |this, window, cx| {
                            window.close_dialog(cx);
                            this.feedback_result(simulate_feedback(cx.http_client(), message.clone()), cx);
                        },
                        cx,
                    )
                });
                let text=draft.preview;
                let actions=h_flex().w_full().gap_2().flex_wrap().justify_end()
                    .child(ws.action_btn("settings-feedback-copy-scrubbed","Copy Scrubbed",BtnStyle::Default,
                        empty||preview,move |this,_,cx|{
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        this.update_settings_ui(cx,|s|s.d.feedback.notice=Some("Copied scrubbed feedback.".into()));
                    },cx))
                    .child(ws.action_btn("settings-feedback-export","Save Package…",BtnStyle::Default,
                        preview||(empty&&draft.images.is_empty()),|this,_,cx|this.pick_feedback_files(true,cx),cx))
                    .children(submit)
                    .child(Button::new("settings-feedback-done").small().primary()
                        .label(if pilot { "Cancel" } else { "Done" }).on_click(|_, w, cx| w.close_dialog(cx)));
                dialog.entrance(DialogEntrance::None).title("Feedback & Bug Report").centered()
                    .w(px(532.)).child(panel).footer(actions)
            })
        });
        window.defer(cx, move |w, cx| w.focus(&focus, cx));
    }
}
