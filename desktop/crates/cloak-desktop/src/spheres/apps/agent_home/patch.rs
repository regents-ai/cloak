//! Review an isolated worker’s exact changes in Agent Home.

use super::super::state::{AppsUiState, Slot};
use crate::integration_shell::spawn_bg_guarded;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::agent_home::PeerPatch;
use cloak_desktop_service::domains::peer_bridge::PeerCliWorkerSummary;
use cloak_desktop_service::{AgentHomeOp, VerifiedAgentHomeOp};
use cloak_ui_kit::{Btn, ConfirmSheet, NoticeTone, UiSurface};
use gpui_kit::component::{
    ActiveTheme as _,
    diff::{Diff, DiffFile, DiffState},
};
use gpui_kit::*;
use uuid::Uuid;

type WorkerStamp = (usize, Option<String>, Option<String>);

fn stamp_of(w: &PeerCliWorkerSummary) -> WorkerStamp {
    (
        w.worktree_changed_files,
        w.worktree_status_label.clone(),
        w.worktree_diff_stat.clone(),
    )
}

#[derive(Debug, Clone)]
pub struct PeerPatchReview {
    pub patch: std::rc::Rc<PeerPatch>,
    diff_state: Entity<DiffState>,
    summary: Option<String>,
    stamp: WorkerStamp,
}

impl PeerPatchReview {
    fn new(patch: PeerPatch, stamp: WorkerStamp, cx: &mut App) -> Self {
        // Show the original bytes for changes the line viewer cannot explain, including
        // permission edits and empty files. Never hide a file behind a partial parse.
        let mut files = DiffFile::parse(&patch.diff).unwrap_or_default();
        let mut count = 0;
        for line in patch.diff.lines() {
            if line.starts_with("diff --git ") {
                count += 1;
            } else if line.starts_with("old mode ")
                || line.starts_with("new mode ")
                || line.starts_with("new file mode ") && line != "new file mode 100644"
                || line.starts_with("deleted file mode ") && line != "deleted file mode 100644"
            {
                files.clear();
                break;
            }
        }
        if count != files.len()
            || files
                .iter()
                .any(|f| f.is_binary() || f.is_truncated() || f.additions() + f.deletions() == 0)
        {
            files.clear();
        }
        let summary = (!files.is_empty()).then(|| {
            let added: usize = files.iter().map(DiffFile::additions).sum();
            let removed: usize = files.iter().map(DiffFile::deletions).sum();
            let count = cloak_ui_kit::Format::plural(files.len(), "file", "files");
            format!("{count} · +{added} −{removed}")
        });
        let diff_state = cx.new(|cx| DiffState::new(files, cx));
        Self {
            patch: std::rc::Rc::new(patch),
            diff_state,
            summary,
            stamp,
        }
    }

    pub fn matches_worker(&self, w: &PeerCliWorkerSummary) -> bool {
        w.worker_id == self.patch.worker_id
            && w.worktree_can_apply
            && !w.active
            && self.stamp == stamp_of(w)
    }
}

#[derive(Debug, Clone, Default)]
pub struct PeerPatchState {
    pub review: Option<PeerPatchReview>,
    pub loading: Option<Uuid>,
}

impl PeerPatchState {
    fn active_worker(&self) -> Option<Uuid> {
        self.review
            .as_ref()
            .map(|r| r.patch.worker_id)
            .or(self.loading)
    }

    pub fn is_open(&self) -> bool {
        self.active_worker().is_some()
    }

    pub fn clear(&mut self) {
        self.review = None;
        self.loading = None;
    }

    pub fn clear_for_op(&mut self, op: &AgentHomeOp) -> bool {
        let hit = match op {
            AgentHomeOp::DiscardPeerWorkerWorktree { worker_id }
            | AgentHomeOp::StopPeerWorker { worker_id } => self.active_worker() == Some(*worker_id),
            AgentHomeOp::StopAllPeerWorkers => self.is_open(),
            _ => false,
        };
        if hit {
            self.clear();
        }
        hit
    }

    pub fn matches_op(&self, op: &VerifiedAgentHomeOp) -> bool {
        let VerifiedAgentHomeOp::ApplyPeerWorkerPatch {
            worker_id,
            expected_sha256,
            ..
        } = op
        else {
            return true;
        };
        !expected_sha256.trim().is_empty()
            && self.review.as_ref().is_some_and(|r| {
                r.patch.worker_id == *worker_id && r.patch.sha256 == *expected_sha256
            })
    }

    pub fn sync(&mut self, workers: &[PeerCliWorkerSummary]) -> bool {
        let Some(wid) = self.active_worker() else {
            return false;
        };
        let keep = workers
            .iter()
            .find(|w| w.worker_id == wid)
            .is_some_and(|w| {
                w.worktree_can_apply
                    && !w.active
                    && self.review.as_ref().is_none_or(|r| r.matches_worker(w))
            });
        if !keep {
            self.clear();
        }
        !keep
    }
}

impl WorkspaceWindow {
    pub(super) fn review_peer_patch(&self, worker_id: Option<Uuid>, cx: &mut Context<Self>) {
        let Some(worker_id) = worker_id else {
            self.update_apps_ui(cx, AppsUiState::clear_peer_patch);
            return;
        };
        let sess = self.session.read(cx);
        if sess.locked || sess.os_auth_in_progress || self.is_any_break_ui_active(cx) {
            return;
        }
        let (start_gen, start_epoch, svc) = (
            sess.service_generation,
            sess.policy_epoch,
            self.service.clone(),
        );
        let seq = {
            let st = self.apps_ui_mut(cx);
            if st.slot(Slot::AhAction).busy {
                return;
            }
            st.peer_patch.review = None;
            st.peer_patch.loading = Some(worker_id);
            st.slot_mut(Slot::AhPeerPatch).next()
        };
        cx.notify();
        spawn_bg_guarded(
            cx,
            move || svc.review_peer_patch(worker_id),
            move |t, cx| {
                let s = t.session.read(cx);
                !s.locked
                    && s.service_generation == start_gen
                    && s.policy_epoch == start_epoch
                    && !t.is_any_break_ui_active(cx)
                    && t.apps_ui(cx).is_some_and(|st| {
                        st.slot(Slot::AhPeerPatch).seq == seq
                            && st.peer_patch.loading == Some(worker_id)
                    })
            },
            move |t, res, cx| match res {
                Ok(patch) if patch.worker_id != worker_id => t.update_apps_ui(cx, |st| {
                    st.clear_peer_patch();
                    st.set_notice(
                        NoticeTone::SecurityOrange,
                        "Loaded patch did not match the selected worker.",
                    );
                }),
                Ok(patch) => {
                    let stamp = t.apps_ui(cx).and_then(|st| {
                        st.agent_home
                            .peers
                            .workers
                            .iter()
                            .find(|w| w.worker_id == worker_id && w.worktree_can_apply && !w.active)
                            .map(stamp_of)
                    });
                    let Some(stamp) = stamp else {
                        t.update_apps_ui(cx, AppsUiState::clear_peer_patch);
                        return;
                    };
                    let review = PeerPatchReview::new(patch, stamp, cx);
                    t.update_apps_ui(cx, |st| {
                        st.peer_patch.loading = None;
                        st.peer_patch.review = Some(review);
                    });
                }
                Err(err) => t.update_apps_ui(cx, |st| {
                    st.peer_patch.loading = None;
                    st.set_notice(NoticeTone::SecurityOrange, err);
                }),
            },
        );
    }
}

pub(super) fn render_peer_patch_review<V: 'static>(
    review: &PeerPatchReview,
    can_mut: bool,
    on_review: impl Fn(Option<Uuid>, &mut V, &mut Context<V>) + 'static,
    on_verified: impl Fn(VerifiedAgentHomeOp, &mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let short = review.patch.worker_id.simple().to_string();
    let has_sha = !review.patch.sha256.trim().is_empty();
    let close_cb = cx.listener(move |t, _, _, cx| on_review(None, t, cx));
    let border = cx.theme().border;
    let frame = |id| {
        div()
            .id(id)
            .w_full()
            .min_w_0()
            .rounded_sm()
            .border_1()
            .border_color(border)
    };
    let body: AnyElement = if review.summary.is_some() {
        frame(format!("ah-peer-diff-view-{short}"))
            .h(px(280.))
            .overflow_hidden()
            .child(
                Diff::new(&review.diff_state)
                    .line_number(true)
                    .soft_wrap(true)
                    .w_full()
                    .h(px(280.)),
            )
            .into_any_element()
    } else if !review.patch.diff.is_empty() {
        frame(format!("ah-peer-diff-raw-{short}"))
            .max_h(px(280.))
            .overflow_y_scroll()
            .p_2()
            .bg(cx.theme().background)
            .child(UiSurface::selectable_mono(
                format!("ah-peer-diff-raw-text-{short}"),
                review.patch.diff.clone(),
                cx,
            ))
            .into_any_element()
    } else {
        UiSurface::inset_text("No diff text returned for this worktree.", true, cx)
            .into_any_element()
    };
    let op = VerifiedAgentHomeOp::ApplyPeerWorkerPatch {
        worker_id: review.patch.worker_id,
        title: review.patch.title.clone(),
        expected_sha256: review.patch.sha256.clone(),
    };
    let apply_btn = Btn::v_primary(
        format!("ah-peer-worker-apply-{short}"),
        "Apply changes",
        !(can_mut && has_sha),
        move |t, cx| on_verified(op.clone(), t, cx),
        cx,
    );
    let summary = if has_sha {
        review.summary.as_deref().unwrap_or("Original diff")
    } else {
        "Reopen this review."
    };
    ConfirmSheet::modal(
        format!("ah-peer-patch-review-{short}"),
        format!("Review · {}", review.patch.title),
        None,
        format!("ah-peer-patch-close-{short}"),
        close_cb,
        cx,
    )
    .child(body)
    .child(
        UiSurface::bar()
            .justify_between()
            .child(UiSurface::quiet(summary.to_owned(), cx))
            .child(apply_btn),
    )
}
