//! Window-scoped Chat & Agent UI entity state (`window.use_keyed_state`),
//! holding GPUI Kit `MessageScrollerState`, `DiffState`, search/rename/steer inputs,
//! per-thread scroll offsets, generation tokens, and dev-only `BreakUiMode`.

use super::saved_work::SavedWork;
use crate::state::AppSession;
use crate::workspace::WorkspaceWindow;
use cloak_desktop_service::domains::voice::VoiceDomainSnapshot;
use cloak_desktop_service::{DesktopService, WorkspaceAgentSnapshot, WorkspaceMessage};
use cloak_ui_kit::{INPUT_MAX_NAME, INPUT_MAX_PATH, capped_input, ensure_global_window_eviction};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    diff::{DiffFile, DiffMode, DiffState},
    input::{InputState, TextareaState},
    message_scroller::MessageScrollerState,
};
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet};

/// Per-window persisted Chat UI flags surviving sphere unmount/remount (`Chat -> Work -> Chat`)
/// and evicted automatically when the window closes.
#[derive(Debug, Clone, Copy)]
struct ChatSidebarPref {
    open: bool,
    narrow_preview_320: bool,
    model_importing: bool,
    model_import_gen: u64,
    model_import_svc_gen: u64,
}

impl Default for ChatSidebarPref {
    fn default() -> Self {
        Self {
            open: true,
            narrow_preview_320: false,
            model_importing: false,
            model_import_gen: 0,
            model_import_svc_gen: 0,
        }
    }
}

cloak_ui_kit::impl_window_store_global!(tuple ChatSidebarPrefGlobal, ChatSidebarPref);

pub(crate) fn load_sidebar_open(window_id: &str, window: &mut Window, cx: &mut App) -> bool {
    ensure_global_window_eviction::<ChatSidebarPref, ChatSidebarPrefGlobal>(window_id, window, cx);
    cx.try_global::<ChatSidebarPrefGlobal>()
        .is_none_or(|g| g.0.read_for(window_id).open)
}

pub(crate) fn set_sidebar_open(window_id: &str, open: bool, window: &mut Window, cx: &mut App) {
    ensure_global_window_eviction::<ChatSidebarPref, ChatSidebarPrefGlobal>(window_id, window, cx);
    cx.default_global::<ChatSidebarPrefGlobal>()
        .0
        .entry_mut(window_id)
        .open = open;
}

pub(crate) fn is_chat_narrow_320(window_id: &str, cx: &App) -> bool {
    cloak_ui_kit::SHOW_BREAK_UI
        && cx
            .try_global::<ChatSidebarPrefGlobal>()
            .is_some_and(|g| g.0.read_for(window_id).narrow_preview_320)
}

pub(crate) fn toggle_chat_narrow_320(window_id: &str, window: &mut Window, cx: &mut App) {
    if !cloak_ui_kit::SHOW_BREAK_UI {
        return;
    }
    ensure_global_window_eviction::<ChatSidebarPref, ChatSidebarPrefGlobal>(window_id, window, cx);
    let entry = cx
        .default_global::<ChatSidebarPrefGlobal>()
        .0
        .entry_mut(window_id);
    entry.narrow_preview_320 = !entry.narrow_preview_320;
}

pub(crate) fn is_chat_model_importing(
    window_id: &str,
    locked: bool,
    svc_gen: u64,
    cx: &App,
) -> bool {
    if locked {
        return false;
    }
    cx.try_global::<ChatSidebarPrefGlobal>().is_some_and(|g| {
        let p = g.0.read_for(window_id);
        p.model_importing && p.model_import_svc_gen == svc_gen
    })
}

pub(crate) fn begin_chat_model_import(
    window_id: &str,
    svc_gen: u64,
    window: &mut Window,
    cx: &mut App,
) -> Option<u64> {
    ensure_global_window_eviction::<ChatSidebarPref, ChatSidebarPrefGlobal>(window_id, window, cx);
    let entry = cx
        .default_global::<ChatSidebarPrefGlobal>()
        .0
        .entry_mut(window_id);
    if entry.model_importing && entry.model_import_svc_gen == svc_gen {
        return None;
    }
    entry.model_import_gen = entry.model_import_gen.saturating_add(1).max(1);
    entry.model_import_svc_gen = svc_gen;
    entry.model_importing = true;
    Some(entry.model_import_gen)
}

pub(crate) fn finish_chat_model_import(window_id: &str, import_gen: u64, cx: &mut App) {
    if !cx.has_global::<ChatSidebarPrefGlobal>() {
        return;
    }
    cx.update_global::<ChatSidebarPrefGlobal, _>(|g, _| {
        if let Some(entry) = g.0.windows.get_mut(window_id)
            && entry.model_import_gen == import_gen
        {
            entry.model_importing = false;
        }
    });
}

/// Reusable small muted helper label across Chat submodules.
pub(crate) fn muted_xs(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Reusable active/inactive `xsmall` toggle button across Chat submodules.
pub(crate) fn toggle_xsmall_btn(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> Button {
    let btn = Button::new(id).xsmall().label(label);
    if active { btn.primary() } else { btn.ghost() }
}

/// Shared immutable rendering context passed across Chat submodules (avoids long argument lists).
pub(crate) struct ChatViewCtx<'a> {
    pub dense: bool,
    pub ws: &'a WorkspaceAgentSnapshot,
    pub voice: &'a VoiceDomainSnapshot,
    pub sess: &'a AppSession,
    pub ui: &'a Entity<ChatUiState>,
    pub chat_input: &'a Entity<TextareaState>,
    pub saved_work: &'a Entity<SavedWork>,
    pub service: &'a DesktopService,
    pub parent: &'a Entity<WorkspaceWindow>,
}

/// Active tab inside the collapsible `Chat -> Details` drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DetailsTab {
    #[default]
    Summary,
    Preferences,
    ToolsAndCloud,
    StorageAndGuest,
}

impl DetailsTab {
    pub const ALL: &'static [Self] = &[
        Self::Summary,
        Self::Preferences,
        Self::ToolsAndCloud,
        Self::StorageAndGuest,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Summary => "chat-details-tab-summary",
            Self::Preferences => "chat-details-tab-prefs",
            Self::ToolsAndCloud => "chat-details-tab-tools",
            Self::StorageAndGuest => "chat-details-tab-storage",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Summary => "Summary",
            Self::Preferences => "Preferences",
            Self::ToolsAndCloud => "Tools & Cloud",
            Self::StorageAndGuest => "Storage & Guest",
        }
    }
}

/// Following the latest message and reading at a fixed offset are distinct positions.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum TranscriptPosition {
    #[default]
    Latest,
    Reading {
        message_id: Option<u64>,
        top: ListOffset,
    },
}

/// Keep only IDs for restoring a reading position after compaction or a window change.
/// The 10k preview has stable virtual indices and needs no materialized messages.
pub(super) struct TranscriptScroller {
    pub state: Entity<MessageScrollerState>,
    dense: bool,
    message_ids: Vec<u64>,
    tail_size: Option<(usize, bool)>,
}

impl TranscriptScroller {
    pub fn new(cx: &mut App) -> Self {
        Self {
            state: cx.new(|cx| MessageScrollerState::new(0, cx)),
            dense: false,
            message_ids: Vec::new(),
            tail_size: None,
        }
    }

    pub fn sync_density(&mut self, dense: bool, cx: &mut App) {
        if self.dense != dense {
            self.dense = dense;
            // Row padding is measured. Keep the current message and its pixel offset.
            self.state
                .update(cx, |sc, cx| sc.remeasure_items(0..sc.item_count(), cx));
        }
    }

    pub fn row_style(&self) -> StyleRefinement {
        StyleRefinement::default().pb(px(if self.dense { 8. } else { 16. }))
    }

    pub fn position(&self, cx: &App) -> TranscriptPosition {
        let sc = self.state.read(cx);
        if sc.is_following_tail() {
            return TranscriptPosition::Latest;
        }
        let top = sc.logical_scroll_top();
        TranscriptPosition::Reading {
            message_id: self.message_ids.get(top.item_ix).copied(),
            top,
        }
    }

    pub fn sync(
        &mut self,
        messages: &[WorkspaceMessage],
        count: usize,
        restore: Option<TranscriptPosition>,
        cx: &mut App,
    ) {
        let prev = self.state.read(cx).item_count();
        let position = restore.unwrap_or_else(|| self.position(cx));
        let moved = match position {
            TranscriptPosition::Reading {
                message_id: Some(id),
                top,
            } => messages.get(top.item_ix).map(|m| m.id) != Some(id),
            _ => false,
        };
        let tail_size = messages.last().map(|m| (m.content.len(), m.streaming));
        let resized = self.tail_size != tail_size;
        self.tail_size = tail_size;

        // Append and remeasure preserve GPUI's follow mode and pixel anchor. Reset
        // only for a new position or a changed history, since reset resumes following.
        let previous_tail = messages.get(..prev).and_then(|rows| rows.last());
        let replaced = self.message_ids.last().copied() != previous_tail.map(|m| m.id);
        if restore.is_some() || moved || count < prev || replaced {
            self.message_ids.clear();
            self.message_ids.extend(messages.iter().map(|m| m.id));
            self.state.update(cx, |sc, cx| {
                sc.reset(count, cx);
                if let TranscriptPosition::Reading { message_id, top } = position {
                    let offset = match message_id {
                        Some(id) if moved => self
                            .message_ids
                            .iter()
                            .position(|&mid| mid == id)
                            .map(|item_ix| ListOffset { item_ix, ..top })
                            .unwrap_or_default(),
                        _ => top,
                    };
                    sc.scroll_to_offset(offset, cx);
                }
            });
        } else if count > prev {
            self.message_ids
                .extend(messages.iter().skip(prev).map(|m| m.id));
            self.state.update(cx, |sc, cx| sc.append(count - prev, cx));
        } else if resized && count > 0 {
            self.state
                .update(cx, |sc, cx| sc.remeasure_items(count - 1..count, cx));
        }
    }
}

/// Window-local interactive state for the unified Chat & Agent sphere.
/// Created via `window.use_keyed_state`, so dropping the window releases 100% of entities.
pub(crate) struct ChatUiState {
    pub(super) scroller: TranscriptScroller,
    scroller_thread_key: String,
    saved_scroll_tops: BTreeMap<String, TranscriptPosition>,

    pub diff_state: Entity<DiffState>,
    pub diff_cache_key: Option<(String, String)>,
    pub diff_mode: DiffMode,
    pub diff_soft_wrap: bool,
    pub show_exact_diff: bool,
    pub before_after_path: Option<String>,

    pub search_input: Entity<InputState>,
    pub search_cache_query: String,
    pub search_cache_revision: u64,
    pub search_cache_live_draft: String,
    pub search_cache_active_thread_id: String,
    pub search_cache_active_popped_out: bool,
    pub search_cache_matched_ids: Option<BTreeSet<String>>,
    pub search_cache_gen: u64,
    pub rename_input: Entity<InputState>,
    pub renaming_thread_id: Option<String>,
    pub folder_input: Entity<InputState>,
    pub folder_picker_open: bool,
    pub excerpt_input: Entity<InputState>,
    pub model_import_input: Entity<InputState>,

    pub sidebar_open: bool,
    pub details_open: bool,
    pub compact_controls_open: bool,
    pub details_tab: DetailsTab,
    pub picker_open: bool,
    pub picker_group: String,
    pub show_prefs_strip: bool,
    pub show_model_import: bool,
    pub model_import_gen: u64,
    pub model_import_session_sub: Option<Subscription>,

    pub ui_generation: u64,
    pub last_service_generation: u64,
    pub status_toast: Option<(u64, String)>,
    pub active_draft_thread_id: String,
    pub dictation_generation: Option<u64>,
    pub last_synced_dictated_draft: String,
    pub last_playback_error: Option<String>,
}

impl ChatUiState {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let scroller = TranscriptScroller::new(cx);
        let diff_state = cx.new(|cx| DiffState::new(Vec::new(), cx));
        let search_input =
            cx.new(|cx| capped_input(window, cx, "Search conversations...", INPUT_MAX_NAME));
        let rename_input =
            cx.new(|cx| capped_input(window, cx, "Rename conversation...", INPUT_MAX_NAME));
        let folder_input =
            cx.new(|cx| capped_input(window, cx, "Choose a project folder…", INPUT_MAX_PATH));
        let excerpt_input = cx.new(|cx| {
            capped_input(
                window,
                cx,
                "Optional reviewed excerpt for the new chat...",
                8_192,
            )
        });
        let model_import_input = cx.new(|cx| {
            capped_input(
                window,
                cx,
                "Choose a .gguf model file or MLX folder…",
                INPUT_MAX_PATH,
            )
        });
        Self {
            scroller,
            scroller_thread_key: String::new(),
            saved_scroll_tops: BTreeMap::new(),
            diff_state,
            diff_cache_key: None,
            diff_mode: DiffMode::Unified,
            diff_soft_wrap: true,
            show_exact_diff: false,
            before_after_path: None,
            search_input,
            search_cache_query: String::new(),
            search_cache_revision: 0,
            search_cache_live_draft: String::new(),
            search_cache_active_thread_id: String::new(),
            search_cache_active_popped_out: false,
            search_cache_matched_ids: None,
            search_cache_gen: 0,
            rename_input,
            renaming_thread_id: None,
            folder_input,
            folder_picker_open: false,
            excerpt_input,
            model_import_input,
            sidebar_open: true,
            details_open: false,
            compact_controls_open: false,
            details_tab: DetailsTab::Summary,
            picker_open: false,
            picker_group: "Local".into(),
            show_prefs_strip: true,
            show_model_import: false,
            model_import_gen: 0,
            model_import_session_sub: None,
            ui_generation: 1,
            last_service_generation: 0,
            status_toast: None,
            active_draft_thread_id: String::new(),
            dictation_generation: None,
            last_synced_dictated_draft: String::new(),
            last_playback_error: None,
        }
    }

    pub fn on_thread_changed(
        &mut self,
        next_id: String,
        svc: &DesktopService,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_draft_thread_id != next_id {
            if self.dictation_generation.take().is_some() {
                let _ = svc.voice_stop_dictation();
            }
            self.last_synced_dictated_draft.clear();
            self.excerpt_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            self.folder_input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
            self.folder_picker_open = false;
            self.renaming_thread_id = None;
            self.before_after_path = None;
            self.active_draft_thread_id = next_id;
        }
    }

    pub fn reset_for_lock(
        &mut self,
        svc: &DesktopService,
        find_input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dictation_generation.take().is_some() {
            let _ = svc.voice_stop_dictation();
        }
        self.last_synced_dictated_draft.clear();
        self.last_playback_error = None;
        self.search_cache_query.clear();
        self.search_cache_live_draft.clear();
        self.search_cache_active_thread_id.clear();
        self.search_cache_matched_ids = None;
        self.search_cache_gen = self.search_cache_gen.saturating_add(1);
        self.saved_scroll_tops.clear();
        self.scroller_thread_key.clear();
        self.before_after_path = None;
        self.renaming_thread_id = None;
        self.folder_picker_open = false;
        self.picker_open = false;
        self.show_model_import = false;
        self.model_import_gen = self.model_import_gen.saturating_add(1);
        self.status_toast = None;
        self.diff_cache_key = None;
        self.diff_state
            .update(cx, |d, cx| d.set_files(Vec::<DiffFile>::new(), cx));
        for inp in [
            &self.search_input,
            &self.rename_input,
            &self.folder_input,
            &self.excerpt_input,
            &self.model_import_input,
            find_input,
        ] {
            inp.update(cx, |i, cx| i.set_value("", window, cx));
        }
    }

    pub fn bump_gen_and_toast(&mut self, msg: impl Into<String>) -> u64 {
        self.ui_generation = self.ui_generation.saturating_add(1);
        let next_gen = self.ui_generation;
        self.status_toast = Some((next_gen, msg.into()));
        next_gen
    }

    pub(super) fn sync_scroller(
        &mut self,
        data: &super::ChatRenderData,
        returned: Option<TranscriptPosition>,
        cx: &mut Context<Self>,
    ) {
        let mut restore = returned;
        if self.scroller_thread_key != data.thread_key {
            if !self.scroller_thread_key.is_empty() {
                self.saved_scroll_tops.insert(
                    std::mem::take(&mut self.scroller_thread_key),
                    self.scroller.position(cx),
                );
            }
            self.scroller_thread_key.clone_from(&data.thread_key);
            let saved = self.saved_scroll_tops.remove(&data.thread_key);
            restore = Some(returned.or(saved).unwrap_or_default());
        }
        let messages = data
            .active_thread
            .as_deref()
            .filter(|_| !data.is_huge_virtual_10k)
            .map_or(&[][..], |t| t.messages.as_ref());
        self.scroller
            .sync(messages, data.virtual_message_count, restore, cx);
    }

    /// Returns true only when `(patch_id, candidate_digest)` differs from the cached `DiffState`.
    pub fn needs_diff_sync(&self, patch_id: &str, digest: &str) -> bool {
        self.diff_cache_key
            .as_ref()
            .is_none_or(|(pid, dig)| pid != patch_id || dig != digest)
    }

    /// Synchronizes `DiffState` ONLY when `(patch_id, candidate_digest)` changes.
    pub fn sync_diff(
        &mut self,
        patch_id: &str,
        digest: &str,
        unified_diff: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.needs_diff_sync(patch_id, digest) {
            return;
        }
        self.diff_cache_key = Some((patch_id.to_owned(), digest.to_owned()));
        let parsed = DiffFile::parse(unified_diff).unwrap_or_default();
        self.diff_state.update(cx, |ds, cx| {
            ds.set_files(parsed, cx);
        });
    }
}
