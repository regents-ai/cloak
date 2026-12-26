//! Development-only viewer for a single, explicitly selected synthetic trial report.

use super::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::hkv_lab::{ArmSummary, Issue, Range, Report, read_report};
use cloak_ui_kit::{Btn, UiSurface};
use gpui_kit::base::SelectableText;
use gpui_kit::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Default)]
pub(super) struct Viewer {
    generation: u64,
    active: Option<Import>,
    report: Option<Arc<Result<Report, Issue>>>,
    details: bool,
    page: usize,
}

struct Import {
    reading: bool,
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
}

impl Drop for Import {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Viewer {
    pub(super) fn clear(&mut self) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            ..Self::default()
        };
    }
}

fn number(x: f64) -> f64 {
    (x * 100.).round() / 100.
}

fn short(hash: Option<&str>) -> &str {
    hash.map_or("Unavailable", |s| &s[..12])
}

fn difference(delta: Option<&Range>, label: &str, down: &str, up: &str) -> String {
    let Some(x) = delta.map(|v| v.median) else {
        return format!("{label}  Unavailable");
    };
    if x == 0.0 {
        return format!("{label} unchanged");
    }
    let direction = if x > 0.0 { down } else { up };
    format!("{label}  {}% {direction}", number(x.abs()))
}

fn unit(value: Option<&Range>, scale: f64, suffix: &str) -> String {
    value.map_or_else(
        || "Unavailable".into(),
        |r| format!("{} {suffix}", number(r.median / scale)),
    )
}

fn workload(name: &str) -> &'static str {
    match name {
        "sustained" => "Sustained",
        "retrieval" => "Retrieval",
        "revision" => "Rule changes",
        "project" => "Project",
        "tools" => "Tools",
        "switch" => "Session switching",
        "concurrent" => "Concurrent",
        _ => "Resume",
    }
}

fn arm_name(a: &ArmSummary) -> &'static str {
    match a.arm.as_str() {
        "hkv_disk" => "HorizonKV · SSD",
        "stock_quantized" => "Quantized cache",
        "stock_saved" => "Saved cache",
        "stock" => "Standard",
        _ => "Local profile",
    }
}

fn measurements(a: &ArmSummary, details: bool) -> String {
    let metric = |key, scale, suffix| unit(a.metrics.get(key), scale, suffix);
    let memory = metric("worker_tree_peak_bytes", 1_073_741_824., "GiB");
    let disk = metric("disk_peak_bytes", 1_073_741_824., "GiB");
    let time = metric("end_to_end_visible_us", 1_000., "ms");
    let speed = unit(a.tokens_per_second.as_ref(), 1., "tokens/s");
    let pause = metric("gap_p95_us", 1_000., "ms");
    let mut text = format!(
        "{} of {} complete\nPeak memory  {memory}\nFirst text  {time}\nSpeed  {speed}\nPause (p95)  {pause}\nDisk  {disk}",
        a.successful, a.observed
    );
    if a.scored > 0 {
        text.push_str(&format!(
            "\n{} of {} passed · {} critical errors",
            a.passed, a.scored, a.critical_errors
        ));
    }
    if details {
        text.push_str(&format!(
            "\nStart  {}\nEnvironment  {}\nCache settings  {}",
            a.start,
            short(a.environment_sha256.as_deref()),
            &a.profile_sha256[..12]
        ));
    }
    text
}

fn issue_text(issue: &Issue) -> String {
    match issue.code {
        "io_error" | "unsafe_file" => "Choose a readable local file.".into(),
        "too_large" => "This report is too large. Choose a smaller report.".into(),
        "duplicate_trial" => format!("Row {} repeats a trial.", issue.row),
        _ if issue.row > 0 => format!("Check row {} of the trial report.", issue.row),
        _ => "Choose a nonempty trial report.".into(),
    }
}

impl WorkspaceWindow {
    fn open_hkv_report(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.local_action_generation(cx) else {
            return;
        };
        let state = local_ui_entity(&self.window_id, cx);
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open local report".into()),
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let id = state.update(cx, |local, _| {
            local.hkv_lab.clear();
            local.hkv_lab.generation
        });
        let task = cx.spawn(async move |weak, cx| {
            let report = match picker.await {
                Ok(Ok(Some(paths))) if paths.len() == 1 => {
                    let _ = weak.update(cx, |window, cx| {
                        window.update_local_ui(cx, |local| {
                            if local.hkv_lab.generation == id
                                && let Some(import) = local.hkv_lab.active.as_mut()
                            {
                                import.reading = true;
                            }
                        });
                    });
                    Some(read_report(paths.into_iter().next().unwrap(), stop).await)
                }
                Ok(Ok(_)) => None,
                _ => Some(Err(Issue {
                    code: "io_error",
                    field: "file",
                    row: 0,
                })),
            };
            let _ = weak.update(cx, |window, cx| {
                let current = window.local_unlocked_generation(cx) == Some(session);
                window.update_local_ui(cx, |state| {
                    let viewer = &mut state.hkv_lab;
                    if viewer.generation == id {
                        viewer.active = None;
                        if current {
                            viewer.report = report.map(Arc::new);
                        }
                    }
                });
            });
        });
        self.update_local_ui(cx, |state| {
            state.hkv_lab.active = Some(Import {
                reading: false,
                cancel,
                _task: task,
            })
        });
    }

    fn show_trials(data: &Report, page: usize, details: bool, cx: &mut Context<Self>) -> Div {
        let mut card = UiSurface::col().min_w_0().text_sm();
        let label = if data.source == "fixture" {
            "Example data"
        } else if data.matched_pairs == 0 || data.counts["ok"] < data.accepted_rows {
            "Incomplete"
        } else {
            "Local measurements · Unverified"
        };
        let mut heading = format!(
            "{label} · Trials {} · Matched pairs {}",
            data.accepted_rows, data.matched_pairs
        );
        for name in ["failed", "skipped", "cancelled", "truncated"] {
            let n = data.counts[name];
            if n > 0 {
                heading.push_str(&format!(" · {n} {name}"));
            }
        }
        let pair = data.pairs.get(page);
        let indices = match pair {
            Some(pair) => pair.arm_indices.as_slice(),
            None => std::slice::from_ref(&data.unpaired_arm_indices[page - data.pairs.len()]),
        };
        let primary = &data.arms[indices[0]];
        let model = short(primary.model_sha256.as_deref());
        let task = workload(&primary.workload);
        let size = primary.target_total_tokens;
        heading.push_str(&format!("\n{task} · {size} tokens · Model ID  {model}"));
        if let Some(pair) = pair {
            let memory = pair.worker_tree_peak_reduction_pct.as_ref();
            let rate = pair.decode_regression_pct.as_ref();
            let mem = difference(memory, "Memory", "lower", "higher");
            let speed = difference(rate, "Speed", "slower", "faster");
            heading.push_str(&format!(
                "\nHorizonKV vs {} · Pairs {}\n{mem} · {speed}",
                arm_name(primary),
                pair.matched
            ));
            if details {
                for (name, delta) in [("Memory saving", memory), ("Speed loss", rate)] {
                    if let Some(values) = delta {
                        heading.push_str(&format!(
                            "\n{name} · {}% to {}% (n = {})",
                            number(values.min),
                            number(values.max),
                            values.n
                        ));
                    }
                }
            }
            if pair.lost + pair.gained + pair.continuation_mismatches > 0 {
                heading.push_str(&format!(
                    "\nTasks  {} lost · {} gained · {} continuation mismatches",
                    pair.lost, pair.gained, pair.continuation_mismatches
                ));
            }
        }
        if details {
            heading.push_str(&format!("\nCampaign  {}", &primary.group_id[..12]));
            for (reason, count) in &data.exclusions {
                let description = match reason.as_str() {
                    "budget" => "Resource limit reached".into(),
                    "missing_evidence" => "Missing run evidence".into(),
                    _ => reason.replace('_', " "),
                };
                heading.push_str(&format!("\n{description} · {count}"));
            }
        }
        card = card.child(SelectableText::new("hkv-heading", heading));
        let results = UiSurface::bar().children(indices.iter().enumerate().map(|(n, i)| {
            let arm = &data.arms[*i];
            UiSurface::outlined_card(("hkv-arm", n), cx)
                .flex_1()
                .min_w(px(190.))
                .max_w_full()
                .child(UiSurface::heading_xs(arm_name(arm)))
                .child(SelectableText::new(
                    ("hkv-results", n),
                    measurements(arm, details),
                ))
        }));
        let pages = data.unpaired_arm_indices.len() + data.pairs.len();
        if pages > 1 {
            let mut step = |id: &'static str, name: &'static str, dest: usize| {
                let change = move |t: &mut Self, cx: &mut Context<Self>| {
                    t.update_local_ui(cx, |s| s.hkv_lab.page = dest)
                };
                Btn::view(id, name, Btn::Secondary, page == dest, change, cx)
            };
            card = card.child(
                UiSurface::bar()
                    .child(step("hkv-back", "Previous", page.saturating_sub(1)))
                    .child(format!("{} of {pages}", page + 1))
                    .child(step("hkv-next", "Next", (page + 1).min(pages - 1))),
            );
        }
        card.child(results)
    }

    pub(super) fn long_context_tests(
        &self,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let state = local_ui_entity(&self.window_id, cx);
        let view = &state.read(cx).hkv_lab;
        let active = view.active.is_some();
        let reading = view.active.as_ref().is_some_and(|i| i.reading);
        let report = view.report.clone();
        let page = view.page;
        let rejected = matches!(report.as_deref(), Some(Err(_)));
        let details = view.details;
        let content = UiSurface::col().min_w_0().text_sm();
        let mut controls = UiSurface::bar();
        let card = match report.as_deref() {
            None if reading => content.child("Checking report…"),
            None if active => content.child("Choose a report…"),
            None => content.child("Compare local reports without sharing them."),
            Some(Err(issue)) => content.child("Report rejected").child(issue_text(issue)),
            Some(Ok(report)) => {
                let label = if details { "Hide details" } else { "Details" };
                let toggle = |t: &mut Self, cx: &mut Context<Self>| {
                    t.update_local_ui(cx, |s| s.hkv_lab.details = !s.hkv_lab.details)
                };
                controls = controls.child(Btn::v_ghost("hkv-info", label, toggle, cx));
                Self::show_trials(report, page, details, cx)
            }
        };
        let label = if rejected {
            "Retry"
        } else {
            "Open local report"
        };
        controls = controls.child(Btn::v_primary(
            "hkv-open",
            label,
            disabled || active,
            Self::open_hkv_report,
            cx,
        ));
        if active || report.is_some() {
            controls = controls.child(Btn::view(
                "hkv-clear",
                if active { "Cancel" } else { "Close" },
                Btn::Secondary,
                false,
                |t: &mut Self, cx| t.update_local_ui(cx, |s| s.hkv_lab.clear()),
                cx,
            ));
        }
        UiSurface::card("hkv-lab", cx)
            .child(
                UiSurface::bar()
                    .justify_between()
                    .child(UiSurface::section_header("Long-context tests", None, cx))
                    .child(controls),
            )
            .child(card)
    }
}
