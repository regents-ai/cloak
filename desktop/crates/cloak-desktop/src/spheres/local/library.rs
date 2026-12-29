//! `Local -> Files & Search` (SQLite FTS5 RAG) and `Local -> Media` renderers with
//! symlink-safe folder inspection, pre-use citation/SHA-256 freshness verification,
//! per-lane generation tokens, and window-close / lock cleanup.

use crate::spheres::local::break_ui::{
    MediaItemRow, RagHitRow, media_items_for_mode, rag_hits_for_mode,
};
use crate::spheres::local::content_tools::{
    ClampedPreviewCard, bordered_alert_card, read_input_raw, reject_windows_reparse_points, ws_cb,
};
use crate::spheres::local::registry::{LocalPage, RowActions, render_virtual_or_empty, vrow_line};
use crate::spheres::local::state::local_ui_entity;
use crate::workspace::WorkspaceWindow;
use cloak_core::credentials::WalletSigningKey as SecretBuf;
use cloak_core::library_archive::{Collection, open_archive_bytes, save_archive};
use cloak_core::rag::media::{MediaCollection, digest as media_sha256_digest};
use cloak_core::rag::{LocalFolderRagIndex, RagError, RagFolderSummary, verify_passage};
use cloak_core::storage::{read_bounded_regular_file_if_present, reject_symlink_path};
pub(crate) use cloak_desktop_service::domains::host_fs_ops::inspect_approved_folder_safe;
use cloak_desktop_service::domains::host_fs_ops::{
    canonicalize_existing_dir, write_temp_media_preview,
};
use cloak_desktop_service::domains::workspace_agent::{
    MAX_CHAT_ATTACHMENT_BYTES, project_commit::ProjectRoot,
};
use cloak_desktop_service::{DesktopService, ProjectGrant, SaveAckScope};
use cloak_ui_kit::{
    BreakUiMode, Btn, Format, InputCap, MetricStrip, NoticeTone, PageHeader, PostureBanner,
    PrivacyBadgeTone, Row, SearchInput, UiSurface, WindowStore,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(windows)]
#[path = "media.rs"]
mod media;

const MAX_BROWSE_PASSAGES: usize = 200;
const MAX_SEARCH_HITS: usize = 80;

struct IndexedFolder {
    grant_id: String,
    grant_name: String,
    root: PathBuf,
    summary: RagFolderSummary,
    index: Mutex<LocalFolderRagIndex>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CitationTarget {
    Passage {
        folder_root: PathBuf,
        relative_path: String,
        citation: String,
        indexed_text: String,
    },
    Media(IndexedMediaEntry),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CitationAction {
    Inspect,
    Copy,
    Attach,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IndexedMediaEntry {
    id: String,
    grant_name: String,
    folder_root: PathBuf,
    relative_path: String,
    kind: &'static str,
    size_bytes: u64,
    sha256: String,
}

#[derive(Debug, Clone)]
struct LiveRagHit {
    row: RagHitRow,
    grant_name: String,
    folder_root: Option<PathBuf>,
}

#[derive(Debug, Clone)]
struct VerifiedExcerpt {
    title: String,
    citation_or_digest: String,
    body: String,
    folder_label: String,
    is_media: bool,
}

#[derive(Default)]
struct CancelLane {
    gen_id: u64,
    active: Option<Arc<AtomicBool>>,
}

impl CancelLane {
    fn cancel(&mut self) {
        if let Some(f) = self.active.take() {
            f.store(false, Ordering::Release);
        }
        self.gen_id = self.gen_id.saturating_add(1);
    }

    fn begin(&mut self) -> (u64, Arc<AtomicBool>) {
        self.cancel();
        let f = Arc::new(AtomicBool::new(true));
        self.active = Some(Arc::clone(&f));
        (self.gen_id, f)
    }
}

impl Drop for CancelLane {
    fn drop(&mut self) {
        self.cancel();
    }
}

enum FolderIndexHandle {
    Scanning(Arc<AtomicBool>),
    Ready {
        folder: Arc<IndexedFolder>,
        media: (Vec<IndexedMediaEntry>, usize),
    },
    Failed(String),
}

impl Drop for FolderIndexHandle {
    fn drop(&mut self) {
        if let Self::Scanning(active) = self {
            active.store(false, Ordering::Release);
        }
    }
}

struct ArchivePrompt {
    pass: Entity<InputState>,
    confirm: Option<Entity<InputState>>,
    _subscriptions: Vec<Subscription>,
}

impl ArchivePrompt {
    fn problem(&self, cx: &App) -> Option<&'static str> {
        let pass = self.pass.read(cx).value();
        if pass.trim().is_empty() {
            return Some("Enter the archive passphrase.");
        }
        let confirm = self.confirm.as_ref()?;
        if pass.chars().count() < 12 {
            Some("Use at least 12 characters.")
        } else if confirm.read(cx).value() != pass {
            Some("Enter the same passphrase in both fields.")
        } else {
            None
        }
    }
}

enum ArchiveAction {
    Export(ProjectGrant, Arc<IndexedFolder>),
    Restore(PathBuf),
}

enum ArchiveRunOutcome {
    Message(String),
    StageV2 {
        preview: Box<cloak_desktop_service::ArchiveRestorePreview>,
        pass: SecretBuf,
        parent_dir: Option<PathBuf>,
    },
}

impl ArchiveAction {
    fn run(
        self,
        file: PathBuf,
        pass: SecretBuf,
        service: DesktopService,
        generation: u64,
        active: Arc<AtomicBool>,
    ) -> Result<ArchiveRunOutcome, String> {
        let check = || {
            if !active.load(Ordering::Acquire)
                || !service
                    .snapshot()
                    .is_ok_and(|s| !s.locked && s.service_generation == generation)
            {
                return Err("Library operation cancelled because the session changed.".to_owned());
            }
            Ok(())
        };
        check()?;
        reject_symlink_path(&file).map_err(|e| e.to_string())?;
        reject_windows_reparse_points(&file, "Choose a regular archive file.")?;
        match self {
            Self::Export(grant, folder) => {
                let root = ProjectRoot::open_verified(
                    grant.root_path.clone(),
                    &grant.dir_identity,
                    true,
                    Default::default(),
                )?;
                let check_grant = || {
                    check()?;
                    root.root()?;
                    if !service.workspace_agent_snapshot().grants.contains(&grant) {
                        return Err(
                            "Folder access changed. Choose an approved folder again.".to_owned()
                        );
                    }
                    Ok(())
                };
                let collection = {
                    let mut db = folder
                        .index
                        .lock()
                        .map_err(|_| "The Library index is unavailable.")?;
                    check_grant()?;
                    Collection::from_folder(&mut db, &folder.summary.id)?
                };
                let bytes = collection.seal(&pass)?;
                check_grant()?;
                save_archive(&file, &bytes)?;
                Ok(ArchiveRunOutcome::Message(format!(
                    "Exported encrypted folder to {}.",
                    file.display()
                )))
            }
            Self::Restore(parent) => {
                let bytes =
                    read_bounded_regular_file_if_present(&file, 128 << 20, "Library archive")
                        .map_err(|e| e.to_string())?
                        .ok_or("The selected archive is no longer available.")?;
                let opened = open_archive_bytes(&bytes, &pass)?;
                if opened.version == 2 {
                    check()?;
                    let preview = service.inspect_library_archive(&file, &pass)?;
                    let parent_dir = preview
                        .has_collection
                        .then(|| inspect_approved_folder_safe(&parent))
                        .transpose()?;
                    check()?;
                    return Ok(ArchiveRunOutcome::StageV2 {
                        preview: Box::new(preview),
                        pass,
                        parent_dir,
                    });
                }
                let collection = opened
                    .collection
                    .ok_or("Unsupported or damaged Library archive.")?;
                let parent = inspect_approved_folder_safe(&parent)?;
                check()?;
                let restored = collection.restore(&parent)?;
                Ok(ArchiveRunOutcome::Message(format!(
                    "Restored to {}. Approve this folder in Memory & Projects to search it.",
                    restored.display()
                )))
            }
        }
    }
}

#[derive(Default)]
struct LibraryRagState {
    _subs: Vec<Subscription>,
    obs_mask: u8,
    scan_gen: u64,
    search: CancelLane,
    verify: CancelLane,
    renewal: CancelLane,
    archive: CancelLane,
    archive_prompt: Option<ArchivePrompt>,
    last_grants_sig: Vec<(String, PathBuf, u64)>,
    last_query: Option<String>,
    last_locked: bool,
    last_service_gen: u64,
    folders: BTreeMap<String, FolderIndexHandle>,
    media_job: CancelLane,
    ranked: Option<Vec<IndexedMediaEntry>>,
    opened: Option<tempfile::TempDir>,
    live_hits: Vec<LiveRagHit>,
    freshness_error: Option<String>,
    verified_excerpt: Option<VerifiedExcerpt>,
}

impl LibraryRagState {
    fn cancel_archive(&mut self) {
        self.archive.cancel();
        self.archive_prompt = None;
    }

    fn cancel_all(&mut self, clear_cached: bool) {
        self.scan_gen = self.scan_gen.saturating_add(1);
        self.search.cancel();
        self.verify.cancel();
        self.renewal.cancel();
        self.cancel_archive();
        self.folders.clear();
        self.media_job.cancel();
        self.ranked = None;
        self.opened = None;
        self.live_hits.clear();
        self.freshness_error = None;
        self.verified_excerpt = None;
        if clear_cached {
            self.last_grants_sig.clear();
            self.last_query = None;
        }
    }

    fn reset_session(&mut self, locked: bool, generation: u64) {
        self.cancel_all(true);
        self.last_locked = locked;
        self.last_service_gen = generation;
    }

    fn show_excerpt(&mut self, excerpt: VerifiedExcerpt) {
        self.freshness_error = None;
        self.verified_excerpt = Some(excerpt);
    }
}

cloak_ui_kit::impl_window_store_global!(LibraryRagGlobal, Entity<LibraryRagState>);

fn library_rag_entity(window_id: &str, cx: &mut App) -> Entity<LibraryRagState> {
    WindowStore::entity_for::<LibraryRagState, LibraryRagGlobal>(window_id, cx)
}

fn library_page_shell(id: &'static str, window_id: String) -> Stateful<Div> {
    UiSurface::scroll_pane(id).child(WindowStore::mount_hook(move |window, cx| {
        WindowStore::ensure_eviction_with::<Entity<LibraryRagState>, LibraryRagGlobal>(
            &window_id,
            window,
            cx,
            |ent, cx| ent.update(cx, |st, _| st.cancel_all(true)),
        );
    }))
}

fn sub_input_notify(
    inp: Option<Entity<InputState>>,
    cx: &mut Context<WorkspaceWindow>,
) -> Option<Subscription> {
    inp.map(|e| {
        cx.subscribe(&e, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        })
    })
}

pub(super) fn ensure_library_rag_observers(
    ws: &WorkspaceWindow,
    cx: &mut Context<WorkspaceWindow>,
) {
    let rag_ent = library_rag_entity(&ws.window_id, cx);
    let mask = rag_ent.read(cx).obs_mask;
    if mask == 0b111 {
        return;
    }
    let (mut new_subs, mut added) = (Vec::new(), 0u8);
    if mask & 1 == 0 {
        added |= 1;
        let local = local_ui_entity(&ws.window_id, cx);
        new_subs.push(cx.observe(&local, |this, ui, cx| {
            if this.is_any_break_ui_active(cx) || ui.read(cx).active_page != LocalPage::Library {
                library_rag_entity(&this.window_id, cx).update(cx, |st, _| st.cancel_archive());
            }
        }));
        new_subs.push(cx.observe(&ws.session, |this, session, cx| {
            let live = session.read(cx).clone();
            let rag = library_rag_entity(&this.window_id, cx);
            let prev = rag.read(cx).last_service_gen;
            if live.locked || (prev != 0 && prev != live.service_generation) {
                rag.update(cx, |st, _| {
                    st.reset_session(live.locked, live.service_generation)
                });
            }
            if live.locked {
                this.update_local_ui(cx, |s| s.on_session_locked());
            } else {
                cx.notify();
            }
        }));
    }
    let ui = local_ui_entity(&ws.window_id, cx).read(cx);
    let inputs = [ui.rag_filter_input.clone(), ui.website_search_input.clone()];
    for (bit, input) in [2, 4].into_iter().zip(inputs) {
        if mask & bit == 0
            && let Some(sub) = sub_input_notify(input, cx)
        {
            added |= bit;
            new_subs.push(sub);
        }
    }
    if added != 0 {
        rag_ent.update(cx, |st, _| {
            st.obs_mask |= added;
            st._subs.extend(new_subs);
        });
    }
}

pub(super) fn pick_path(
    cx: &App,
    directories: bool,
    prompt: &'static str,
) -> Task<anyhow::Result<Option<PathBuf>>> {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: !directories,
        directories,
        multiple: false,
        prompt: Some(prompt.into()),
    });
    cx.background_spawn(async move { Ok(picked.await??.and_then(|mut paths| paths.pop())) })
}

impl CitationTarget {
    fn folder_root(&self) -> &Path {
        match self {
            Self::Passage { folder_root, .. } => folder_root,
            Self::Media(file) => &file.folder_root,
        }
    }
}

/// Verifies against live disk bytes that an indexed passage or media file has not changed or moved.
pub(crate) fn verify_citation_freshness(target: &CitationTarget) -> Result<(), String> {
    verify_citation(target, false).map(|_| ())
}

fn verify_citation(target: &CitationTarget, attach: bool) -> Result<Vec<u8>, String> {
    let canon = inspect_approved_folder_safe(target.folder_root())?;
    let unavail = || {
        format!(
            "Approved folder {} is unavailable. Rescan first.",
            canon.display()
        )
    };
    match target {
        CitationTarget::Passage {
            relative_path: rel,
            citation,
            indexed_text: text,
            ..
        } => match verify_passage(&canon, rel, citation, text) {
            Ok(true) if attach => Ok(format!("Source: {rel} ({citation})\n\n{text}").into_bytes()),
            Ok(true) => Ok(Vec::new()),
            Ok(false) => Err(format!(
                "Source changed or moved since indexing ({rel} [{citation}]). Rescan folders first."
            )),
            Err(RagError::FolderChanged | RagError::InvalidFolder(_)) => Err(unavail()),
            Err(_) => Err(format!(
                "Source changed, moved, or became unreadable ({rel} [{citation}]). Rescan first."
            )),
        },
        CitationTarget::Media(file) => {
            let changed = || {
                format!(
                    "{} changed or moved. Rescan folders first.",
                    file.relative_path
                )
            };
            let col = MediaCollection::open(&canon).map_err(|_| unavail())?;
            let bytes = col.source(&file.relative_path).map_err(|_| changed())?;
            if attach && bytes.len() as u64 > MAX_CHAT_ATTACHMENT_BYTES {
                return Err("Media attachments must be at most 25 MiB.".into());
            }
            if media_sha256_digest(&bytes) != file.sha256 {
                return Err(changed());
            }
            Ok(bytes)
        }
    }
}

fn scan_approved_folder_off_thread(
    grant_id: String,
    grant_name: String,
    root: PathBuf,
    active: Arc<AtomicBool>,
) -> Result<Option<FolderIndexHandle>, String> {
    let alive = || active.load(Ordering::Acquire);
    if !alive() {
        return Ok(None);
    }
    let canon = inspect_approved_folder_safe(&root)?;
    if !alive() {
        return Ok(None);
    }
    let mut db = LocalFolderRagIndex::in_memory()
        .map_err(|e| format!("Could not initialize local index: {e}"))?;
    let summary = db
        .add_and_index_folder(&canon)
        .map_err(|e| format!("Could not index folder '{grant_name}': {e}"))?;
    let (mut media, mut candidates) = (Vec::new(), 0);
    if alive()
        && let Ok(col) = MediaCollection::open(&canon)
        && let Ok((paths, skipped)) = col.paths()
    {
        candidates = paths.len() + skipped;
        let pack_media = cloak_platform::PlatformCapabilities::current().offline_media_search_pack;
        let max_media = if pack_media { 1_024 } else { 256 };
        for (ix, rel) in paths.into_iter().enumerate() {
            let scanned = if pack_media { media.len() } else { ix };
            if scanned == max_media {
                break;
            }
            if !alive() {
                return Ok(None);
            }
            let Ok(bytes) = col.source(&rel) else {
                continue;
            };
            let wav = rel.to_ascii_lowercase().ends_with(".wav");
            media.push(IndexedMediaEntry {
                id: format!("live-med-{grant_id}-{ix}"),
                grant_name: grant_name.clone(),
                folder_root: canon.clone(),
                kind: Format::pick(wav, "WAV · Audio", "PNG · Image"),
                relative_path: rel,
                size_bytes: bytes.len() as u64,
                sha256: media_sha256_digest(&bytes),
            });
        }
    }
    let skipped = candidates - media.len();
    Ok(alive().then(|| FolderIndexHandle::Ready {
        folder: Arc::new(IndexedFolder {
            grant_id,
            grant_name,
            root: canon,
            summary,
            index: Mutex::new(db),
        }),
        media: (media, skipped),
    }))
}

fn run_live_rag_query(
    folders: Vec<Arc<IndexedFolder>>,
    query: String,
    active: Arc<AtomicBool>,
) -> Vec<LiveRagHit> {
    let alive = || active.load(Ordering::Acquire);
    let trimmed = query.trim();
    let mut scored: Vec<(f64, LiveRagHit)> = Vec::new();
    for folder in folders {
        if !alive() || (trimmed.is_empty() && scored.len() >= MAX_BROWSE_PASSAGES) {
            return if alive() {
                scored.into_iter().map(|(_, r)| r).collect()
            } else {
                Vec::new()
            };
        }
        let Ok(db) = folder.index.lock() else {
            continue;
        };
        let (gid, fid) = (&folder.grant_id, &folder.summary.id);
        let hit = |id, rel_path, citation, snippet, tags| LiveRagHit {
            row: RagHitRow {
                id,
                rel_path,
                citation,
                snippet,
                tags,
            },
            grant_name: folder.grant_name.clone(),
            folder_root: Some(folder.root.clone()),
        };
        if trimmed.is_empty() {
            let rem = MAX_BROWSE_PASSAGES.saturating_sub(scored.len());
            let Ok(docs) = db.library_documents_limited(fid, rem) else {
                continue;
            };
            for doc in docs {
                let path = doc.relative_path;
                let slug = path.replace('/', "-");
                for (p_ix, p) in doc.passages.into_iter().enumerate() {
                    if !alive() {
                        return Vec::new();
                    }
                    let id = format!("live-rag-{gid}-{slug}-{p_ix}");
                    scored.push((
                        0.0,
                        hit(id, path.clone(), p.citation, p.text, String::new()),
                    ));
                }
            }
        } else if let Ok(hits) = db.scoped_search(Some(fid), trimmed, MAX_SEARCH_HITS) {
            for (ix, h) in hits.into_iter().enumerate() {
                if !alive() {
                    return Vec::new();
                }
                let tags = h
                    .tags
                    .iter()
                    .map(|t| format!("#{t}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                let id = format!("live-hit-{gid}-{ix}");
                let row = hit(id, h.relative_path, h.citation, h.snippet, tags);
                scored.push((h.score, row));
            }
        }
    }
    if !trimmed.is_empty() {
        scored.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then_with(|| a.1.row.rel_path.cmp(&b.1.row.rel_path))
                .then_with(|| a.1.row.citation.cmp(&b.1.row.citation))
        });
        scored.truncate(MAX_SEARCH_HITS);
    }
    scored.into_iter().map(|(_, h)| h).collect()
}

fn run_renewal_audit_off_thread(grants: Vec<PathBuf>, active: Arc<AtomicBool>) -> Option<String> {
    let alive = || active.load(Ordering::Acquire);
    if !alive() {
        return None;
    }
    if grants.is_empty() {
        return Some("Renewal report: 0 approved folders granted. Grant a folder in Memory & Projects first.".into());
    }
    let (mut ok, mut flagged, mut files, mut chunks) = (0, 0, 0, 0);
    for path in grants {
        if !alive() {
            return None;
        }
        match inspect_approved_folder_safe(&path).and_then(|c| {
            LocalFolderRagIndex::in_memory()
                .and_then(|mut idx| idx.add_and_index_folder(&c))
                .map_err(|e| e.to_string())
        }) {
            Ok(s) => {
                ok += 1;
                files += s.file_count;
                chunks += s.chunk_count;
            }
            Err(_) => flagged += 1,
        }
    }
    alive().then(|| {
        format!(
            "Renewal audit complete: {} readable, {flagged} flagged/symlinked, {} indexed ({}), .env & key files excluded.",
            Format::plural(ok, "folder", "folders"),
            Format::plural(files, "file", "files"),
            Format::plural(chunks, "passage", "passages"),
        )
    })
}

enum MediaRowItem {
    Live(IndexedMediaEntry),
    Preview(MediaItemRow),
}

fn citation_actions<T: Clone + 'static>(
    item: &T,
    id: &str,
    actions: &[(&str, &'static str, CitationAction)],
    handle: fn(&mut WorkspaceWindow, &T, CitationAction, &mut Context<WorkspaceWindow>),
    cx: &Context<WorkspaceWindow>,
) -> RowActions {
    let mut buttons = actions.iter().map(|&(prefix, label, action)| {
        let item = item.clone();
        let click = cx.listener(move |this, _, _, cx| handle(this, &item, action, cx));
        Btn::act(format!("{prefix}{id}"), label, Btn::Ghost, click)
    });
    RowActions {
        primary: buttons.next(),
        more: Some(UiSurface::row_wrap().children(buttons)),
    }
}

fn grants_signature(grants: &[ProjectGrant]) -> Vec<(String, PathBuf, u64)> {
    grants
        .iter()
        .map(|g| (g.id.clone(), g.root_path.clone(), g.generation))
        .collect()
}

impl WorkspaceWindow {
    pub(super) fn active_project_grants(&self) -> Vec<ProjectGrant> {
        self.service
            .workspace_agent_snapshot()
            .grants
            .into_iter()
            .filter(|g| !g.revoked)
            .collect()
    }

    fn spawn_rag_bg<T: Send + 'static>(
        &self,
        active: Arc<AtomicBool>,
        work: impl FnOnce(Arc<AtomicBool>) -> T + Send + 'static,
        on_done: impl FnOnce(&mut Self, &Entity<LibraryRagState>, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let svc_gen = self.session.read(cx).service_generation;
        let rag_done = library_rag_entity(&self.window_id, cx);
        let worker_flag = Arc::clone(&active);
        cx.spawn(async move |weak, cx| {
            let out = cx
                .background_executor()
                .spawn(async move { work(worker_flag) })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let s = this.session.read(cx);
                if s.locked || s.service_generation != svc_gen || !active.load(Ordering::Acquire) {
                    return;
                }
                on_done(this, &rag_done, out, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn sync_live_rag_state(
        &self,
        grants: &[ProjectGrant],
        query: Option<&str>,
        mode: BreakUiMode,
        cx: &mut Context<Self>,
    ) -> Entity<LibraryRagState> {
        let rag = library_rag_entity(&self.window_id, cx);
        if mode != BreakUiMode::Normal {
            return rag;
        }
        let session = self.session.read(cx);
        let service_gen = session.service_generation;
        let st = rag.read(cx);
        if session.locked {
            if !st.last_locked
                || !st.folders.is_empty()
                || !st.live_hits.is_empty()
                || st.verified_excerpt.is_some()
                || st.search.active.is_some()
            {
                rag.update(cx, |st, _| st.reset_session(true, service_gen));
            }
            return rag;
        }
        let sig = grants_signature(grants);
        let rescan =
            st.last_service_gen != service_gen || st.last_locked || st.last_grants_sig != sig;
        let next_query = query.filter(|q| st.last_query.as_deref() != Some(*q));
        rag.update(cx, |st, _| {
            st.last_locked = false;
            st.last_service_gen = service_gen;
            if let Some(q) = next_query {
                st.last_query = Some(q.to_owned());
            }
        });
        if rescan {
            self.launch_folder_scans(grants, sig, cx);
        } else if let Some(q) = next_query {
            self.launch_rag_query(q.to_owned(), cx);
        }
        rag
    }

    pub(super) fn trigger_manual_rag_rescan(&mut self, cx: &mut Context<Self>) {
        if !self.session.read(cx).locked {
            let grants = self.active_project_grants();
            self.launch_folder_scans(&grants, grants_signature(&grants), cx);
            cx.notify();
        }
    }

    fn launch_folder_scans(
        &self,
        grants: &[ProjectGrant],
        sig: Vec<(String, PathBuf, u64)>,
        cx: &mut Context<Self>,
    ) {
        let rag = library_rag_entity(&self.window_id, cx);
        let exp_gen = rag.update(cx, |st, _| {
            st.cancel_all(false);
            st.last_grants_sig = sig;
            st.scan_gen
        });
        for g in grants {
            let active = Arc::new(AtomicBool::new(true));
            let (gid, gname, groot) = (g.id.clone(), g.name.clone(), g.root_path.clone());
            let scan = FolderIndexHandle::Scanning(Arc::clone(&active));
            rag.update(cx, |st, _| {
                st.folders.insert(g.id.clone(), scan);
            });
            let (grant_id, grant_name) = (g.id.clone(), g.name.clone());
            self.spawn_rag_bg(
                active,
                move |flag| scan_approved_folder_off_thread(gid, gname, groot, flag),
                move |this, rag_done, res, cx| {
                    if rag_done.read(cx).scan_gen != exp_gen {
                        return;
                    }
                    let handle = match res {
                        Ok(Some(ready)) => ready,
                        Ok(None) => return,
                        Err(reason) => FolderIndexHandle::Failed(format!("{grant_name}: {reason}")),
                    };
                    let ready = matches!(handle, FolderIndexHandle::Ready { .. });
                    rag_done.update(cx, |st, _| {
                        st.folders.insert(grant_id, handle);
                    });
                    if ready {
                        let q = rag_done.read(cx).last_query.clone().unwrap_or_default();
                        this.launch_rag_query(q, cx);
                    }
                },
                cx,
            );
        }
    }

    fn launch_rag_query(&self, query: String, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return;
        }
        let rag = library_rag_entity(&self.window_id, cx);
        let folders: Vec<_> = rag
            .read(cx)
            .folders
            .values()
            .filter_map(|e| match e {
                FolderIndexHandle::Ready { folder, .. } => Some(Arc::clone(folder)),
                _ => None,
            })
            .collect();
        if folders.is_empty() {
            rag.update(cx, |st, _| {
                st.search.cancel();
                st.live_hits.clear();
            });
            return;
        }
        let (exp_gen, active) = rag.update(cx, |st, _| st.search.begin());
        self.spawn_rag_bg(
            active,
            move |flag| run_live_rag_query(folders, query, flag),
            move |_, rag_done, hits, cx| {
                rag_done.update(cx, |st, _| {
                    if st.search.gen_id == exp_gen {
                        st.live_hits = hits;
                        st.search.active = None;
                    }
                });
            },
            cx,
        );
    }

    fn trigger_renewal_audit(&self, cx: &mut Context<Self>) {
        if self.session.read(cx).locked {
            return;
        }
        let grants: Vec<_> = self
            .active_project_grants()
            .into_iter()
            .map(|g| g.root_path)
            .collect();
        let (exp_gen, active) =
            library_rag_entity(&self.window_id, cx).update(cx, |st, _| st.renewal.begin());
        self.spawn_rag_bg(
            active,
            move |flag| run_renewal_audit_off_thread(grants, flag),
            move |this, rag_done, report, cx| {
                if rag_done.read(cx).renewal.gen_id != exp_gen {
                    return;
                }
                rag_done.update(cx, |st, _| st.renewal.active = None);
                if let Some(msg) = report {
                    this.update_local_ui(cx, |s| s.rag_renewal_notice = Some(msg));
                }
            },
            cx,
        );
    }

    pub(super) fn grant_still_active_for_root(&self, root: &Path) -> bool {
        let Some(target) = canonicalize_existing_dir(root) else {
            return false;
        };
        self.active_project_grants()
            .into_iter()
            .any(|g| canonicalize_existing_dir(&g.root_path).is_some_and(|c| c == target))
    }

    fn record_freshness_failure(
        &mut self,
        rag: &Entity<LibraryRagState>,
        msg: String,
        cx: &mut Context<Self>,
    ) {
        rag.update(cx, |st, _| {
            st.verified_excerpt = None;
            st.freshness_error = Some(msg.clone());
        });
        self.set_local_status_notice(msg, cx);
    }

    fn apply_verified_citation_action(
        &mut self,
        ex: &VerifiedExcerpt,
        action: CitationAction,
        origin: Option<(SaveAckScope, u64)>,
        bytes: &[u8],
        cx: &mut Context<Self>,
    ) -> String {
        let (name, cite) = (&ex.title, &ex.citation_or_digest);
        match action {
            CitationAction::Inspect => format!("Verified fresh on disk: {name}."),
            CitationAction::Copy => {
                let clip = if ex.body.is_empty() {
                    format!("{name}\n{cite}")
                } else {
                    format!("{name} [{cite}]\n\n{}", ex.body)
                };
                cx.write_to_clipboard(ClipboardItem::new_string(clip));
                format!("Verified fresh and copied {cite} to clipboard.")
            }
            CitationAction::Attach => match origin {
                None => format!(
                    "Verified fresh, but could not attach {name} (open or create a Chat thread first)."
                ),
                Some((scope, rev)) => match self
                    .service
                    .workspace_attach_bytes_to_thread_scoped(&scope, rev, name, bytes)
                {
                    Ok(_) => format!("Verified fresh and attached {name} to Chat."),
                    Err(e) => format!("Verified fresh, but could not attach {name}: {e}"),
                },
            },
        }
    }

    fn verify_and_use_citation(
        &mut self,
        target: CitationTarget,
        excerpt: VerifiedExcerpt,
        action: CitationAction,
        cx: &mut Context<Self>,
    ) {
        let Some(exp_svc_gen) = self.library_session(cx) else {
            return;
        };
        let origin = if action == CitationAction::Attach {
            let tid = self.service.workspace_agent_snapshot().active_thread_id;
            self.service
                .chat_get_thread(&tid)
                .map(|v| (v.scope, v.draft_rev))
        } else {
            None
        };
        let root = target.folder_root().to_owned();
        let rag = library_rag_entity(&self.window_id, cx);
        const REVOKED: &str = "Folder access changed. Approve the folder and rescan.";
        if !self.grant_still_active_for_root(&root) {
            return self.record_freshness_failure(&rag, REVOKED.into(), cx);
        }
        let (_, active) = rag.update(cx, |st, _| st.verify.begin());
        self.spawn_rag_bg(
            active,
            move |flag| {
                if !flag.load(Ordering::Acquire) {
                    return Err("Verification cancelled.".into());
                }
                let bytes = verify_citation(&target, action == CitationAction::Attach)?;
                let preview = if let CitationTarget::Media(file) = target
                    && action == CitationAction::Inspect
                {
                    Some(write_temp_media_preview(&file.relative_path, &bytes)?)
                } else {
                    None
                };
                Ok((bytes, preview))
            },
            move |this, rag, outcome, cx| {
                if this.library_session(cx) != Some(exp_svc_gen) {
                    return;
                }
                if !this.grant_still_active_for_root(&root) {
                    return this.record_freshness_failure(rag, REVOKED.into(), cx);
                }
                let (bytes, preview) = match outcome {
                    Ok(value) => value,
                    Err(e) => return this.record_freshness_failure(rag, e, cx),
                };
                if let Some((dir, path)) = preview {
                    cx.open_with_system(&path);
                    rag.update(cx, |st, _| st.opened = Some(dir));
                }
                let msg = this.apply_verified_citation_action(&excerpt, action, origin, &bytes, cx);
                rag.update(cx, |st, _| st.show_excerpt(excerpt));
                this.set_local_status_notice(msg, cx);
            },
            cx,
        );
    }

    fn render_rag_excerpt_and_error(
        rag: &Entity<LibraryRagState>,
        media_only: bool,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        let (freshness_err, excerpt) = {
            let st = rag.read(cx);
            (
                st.freshness_error.clone(),
                st.verified_excerpt
                    .as_ref()
                    .filter(|ex| !media_only || ex.is_media)
                    .cloned(),
            )
        };
        let (btn_id, text_id, heading) = if media_only {
            (
                "media-freshness-rescan-btn",
                "media-freshness-error-text",
                "Media Changed Since Indexing — Rescan Required",
            )
        } else {
            (
                "library-freshness-rescan-btn",
                "library-freshness-error-text",
                "Citation Out of Date — Rescan Required",
            )
        };
        let err_el = freshness_err.map(|msg| {
            let btn = Btn::v_primary(
                btn_id,
                "Rescan Folders",
                false,
                Self::trigger_manual_rag_rescan,
                cx,
            )
            .into_any_element();
            bordered_alert_card(
                None,
                NoticeTone::ErrorRed,
                heading,
                text_id,
                msg,
                Some(btn),
                cx,
            )
        });
        let ex_el = excerpt.map(|ex| {
            let rag = rag.clone();
            let pfx = Format::pick(ex.is_media, "Verified Media Digest", "Verified Passage");
            let close = ws_cb(
                move |_, cx| {
                    rag.update(cx, |st, _| st.verified_excerpt = None);
                    cx.notify();
                },
                cx,
            );
            ClampedPreviewCard::new(
                "rag-verified-excerpt",
                (
                    format!("{pfx} · {}", ex.title),
                    format!("Verified fresh on disk · Folder: {}", ex.folder_label),
                    ex.citation_or_digest,
                    ex.body,
                ),
                ("Close Preview", "Close", close),
            )
            .into_any_element()
        });
        (err_el, ex_el)
    }

    fn handle_rag_hit_action(
        &mut self,
        hit: &LiveRagHit,
        action: CitationAction,
        cx: &mut Context<Self>,
    ) {
        let row = &hit.row;
        let ex = VerifiedExcerpt {
            title: row.rel_path.clone(),
            citation_or_digest: row.citation.clone(),
            body: row.snippet.clone(),
            folder_label: hit.grant_name.clone(),
            is_media: false,
        };
        if let Some(folder_root) = hit.folder_root.clone() {
            let target = CitationTarget::Passage {
                folder_root,
                relative_path: ex.title.clone(),
                citation: ex.citation_or_digest.clone(),
                indexed_text: ex.body.clone(),
            };
            return self.verify_and_use_citation(target, ex, action, cx);
        }
        library_rag_entity(&self.window_id, cx).update(cx, |st, _| st.show_excerpt(ex));
        if action == CitationAction::Copy {
            cx.write_to_clipboard(ClipboardItem::new_string(row.citation.clone()));
            self.set_local_status_notice(
                format!("Copied preview citation {} to clipboard.", row.citation),
                cx,
            );
        } else if action == CitationAction::Attach {
            self.set_local_status_notice(
                "Preview citations are synthetic BreakUI data and are not attached to Chat.".into(),
                cx,
            );
        }
        cx.notify();
    }

    fn handle_media_action(
        &mut self,
        m: &IndexedMediaEntry,
        action: CitationAction,
        cx: &mut Context<Self>,
    ) {
        let excerpt = VerifiedExcerpt {
            title: m.relative_path.clone(),
            citation_or_digest: format!("sha256:{}", m.sha256),
            body: String::new(),
            folder_label: m.grant_name.clone(),
            is_media: true,
        };
        self.verify_and_use_citation(CitationTarget::Media(m.clone()), excerpt, action, cx);
    }

    fn rag_actions(id: &'static str, narrow: bool, disabled: bool, cx: &mut Context<Self>) -> Div {
        let label = Format::pick(narrow, "Rescan", "Rescan Folders");
        let rescan = Self::trigger_manual_rag_rescan;
        UiSurface::row_wrap().child(Btn::view(id, label, Btn::Ghost, disabled, rescan, cx))
    }

    fn library_session(&self, cx: &App) -> Option<u64> {
        self.local_action_generation(cx)
            .filter(|generation| *generation == self.session.read(cx).service_generation)
    }

    fn open_archive_prompt(&self, export: bool, window: &mut Window, cx: &mut Context<Self>) {
        let rag = library_rag_entity(&self.window_id, cx);
        if self.library_session(cx).is_none() || rag.read(cx).archive.active.is_some() {
            return;
        }
        let mut masked = |label: &'static str| {
            cx.new(|cx| InputCap::capped_input(window, cx, label, 1024).masked(true))
        };
        let pass = masked("Passphrase");
        let confirm = export.then(|| masked("Confirm passphrase"));
        let _subscriptions = [Some(pass.clone()), confirm.clone()]
            .into_iter()
            .filter_map(|i| sub_input_notify(i, cx))
            .collect();
        rag.update(cx, |st, _| {
            st.archive_prompt = Some(ArchivePrompt {
                pass,
                confirm,
                _subscriptions,
            });
        });
        cx.notify();
    }

    fn render_archive_prompt(
        prompt: &ArchivePrompt,
        grants: &[ProjectGrant],
        st: &LibraryRagState,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let problem = prompt.problem(cx);
        let export = prompt.confirm.is_some();
        let (title, desc) = if export {
            (
                "Export an encrypted folder",
                "Only indexed files are included. Keep the passphrase to restore them.",
            )
        } else {
            (
                "Restore an encrypted folder",
                "Choose a folder archive and a destination. Files go into a new folder.",
            )
        };
        let mut form =
            UiSurface::titled_card("library-archive-form", title, Some(desc.into()), None, cx)
                .child(Input::new(&prompt.pass).id("archive-passphrase").w_full())
                .children(
                    prompt
                        .confirm
                        .as_ref()
                        .map(|c| Input::new(c).id("archive-confirm").w_full()),
                )
                .children(problem.map(|t| UiSurface::quiet(t, cx)));
        let pick = |id: ElementId, label: &'static str, src: Option<ProjectGrant>, empty| {
            let click = cx.listener(move |t, _, _, cx| t.pick_library_archive(src.clone(), cx));
            Btn::of(id, label, Btn::Primary, problem.is_some() || empty, click)
        };
        if export {
            form = form.children(grants.iter().filter_map(|g| {
                let FolderIndexHandle::Ready { folder, .. } = st.folders.get(&g.id)? else {
                    return None;
                };
                let n = folder.summary.file_count;
                let id = format!("archive-save-{}", g.id).into();
                Some(Row::sub(
                    g.root_path.display().to_string(),
                    Format::plural(n, "indexed file", "indexed files"),
                    pick(id, "Save…", Some(g.clone()), n == 0),
                    cx,
                ))
            }));
        } else {
            form = form.child(pick(
                "archive-choose-file".into(),
                "Choose archive…",
                None,
                false,
            ));
        }
        let cancel = cx.listener(|this, _, _, cx| {
            library_rag_entity(&this.window_id, cx).update(cx, |st, _| st.cancel_archive());
            cx.notify();
        });
        form.child(Btn::act("archive-cancel", "Cancel", Btn::Ghost, cancel))
    }

    fn pick_library_archive(&self, source: Option<ProjectGrant>, cx: &mut Context<Self>) {
        let Some(generation) = self.library_session(cx) else {
            return;
        };
        let rag = library_rag_entity(&self.window_id, cx);
        let st = rag.read(cx);
        let Some(prompt) = &st.archive_prompt else {
            return;
        };
        if st.archive.active.is_some()
            || prompt.confirm.is_some() != source.is_some()
            || prompt.problem(cx).is_some()
        {
            return;
        }
        let export = match source {
            Some(grant) => match st.folders.get(&grant.id) {
                Some(FolderIndexHandle::Ready { folder, .. }) => {
                    Some(ArchiveAction::Export(grant, Arc::clone(folder)))
                }
                _ => return,
            },
            None => None,
        };
        let (_, active) = rag.update(cx, |st, _| st.archive.begin());
        let service = self.service.clone();
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result: anyhow::Result<Option<ArchiveRunOutcome>> = async {
                let (action, file) = if let Some(action) = export {
                    let save = cx.update(|cx| {
                        cx.prompt_for_new_path(&service.data_dir(), Some("Collection.cloaklibrary"))
                    });
                    let Some(mut path) = save.await?? else {
                        return Ok(None);
                    };
                    if !path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("cloaklibrary"))
                    {
                        path.as_mut_os_string().push(".cloaklibrary");
                    }
                    (action, path)
                } else {
                    let pick = |dirs, label| cx.update(|cx| pick_path(cx, dirs, label));
                    let Some(path) = pick(false, "Choose a .cloaklibrary folder archive").await?
                    else {
                        return Ok(None);
                    };
                    if !active.load(Ordering::Acquire) {
                        return Ok(None);
                    }
                    let Some(parent) = pick(true, "Choose where to restore the folder").await?
                    else {
                        return Ok(None);
                    };
                    (ArchiveAction::Restore(parent), path)
                };
                let pass = weak.update(cx, |this, cx| {
                    if !active.load(Ordering::Acquire)
                        || this.library_session(cx) != Some(generation)
                    {
                        return None;
                    }
                    let prompt = rag.update(cx, |st, _| st.archive_prompt.take())?;
                    Some(SecretBuf::new(prompt.pass.read(cx).value().to_string()))
                })?;
                let Some(pass) = pass else { return Ok(None) };
                let worker = Arc::clone(&active);
                service
                    .runtime_bridge()
                    .handle()
                    .spawn_blocking(move || action.run(file, pass, service, generation, worker))
                    .await
                    .map_err(|_| anyhow::anyhow!("Library operation interrupted. Try again."))?
                    .map(Some)
                    .map_err(anyhow::Error::msg)
            }
            .await;
            let _ = weak.update(cx, |this, cx| {
                if !active.load(Ordering::Acquire) {
                    return;
                }
                rag.update(cx, |st, _| st.cancel_archive());
                cx.notify();
                if this.library_session(cx) == Some(generation) {
                    match result {
                        Ok(Some(ArchiveRunOutcome::Message(msg))) => {
                            this.set_local_status_notice(msg, cx)
                        }
                        Ok(Some(ArchiveRunOutcome::StageV2 {
                            preview,
                            pass,
                            parent_dir,
                        })) => this
                            .stage_v2_archive_restore_from_library(*preview, pass, parent_dir, cx),
                        Ok(None) => {}
                        Err(e) => {
                            this.set_local_status_notice(format!("Library archive error. {e}"), cx)
                        }
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn render_local_library_page(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_content_tools_observers(cx);
        let (locked, mode) = (self.session.read(cx).locked, self.break_ui_mode(cx));
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let scroll = ui.rag_scroll.clone();
        let renewal_note = ui.rag_renewal_notice.clone();
        let media_unavailable = ui.media_unavailable_notice;
        let filter_in = ui.rag_filter_input.clone();
        let raw_q = read_input_raw(&filter_in, cx);
        let grants = self.active_project_grants();
        let rag = self.sync_live_rag_state(&grants, Some(&raw_q), mode, cx);
        let st = rag.read(cx);
        let searching = st.search.active.is_some();
        let auditing = st.renewal.active.is_some();
        let live = mode == BreakUiMode::Normal;
        let (mut scanning, mut ready_folders, mut indexed_files, mut indexed_passages) =
            (0, 0, 0, 0);
        let mut failed = Vec::new();
        for folder in st.folders.values() {
            match folder {
                FolderIndexHandle::Scanning(_) => scanning += 1,
                FolderIndexHandle::Ready { folder, .. } => {
                    ready_folders += 1;
                    indexed_files += folder.summary.file_count;
                    indexed_passages += folder.summary.chunk_count;
                }
                FolderIndexHandle::Failed(msg) => failed.push(msg.clone()),
            }
        }
        let hits = if live {
            st.live_hits.clone()
        } else {
            let q = raw_q.to_ascii_lowercase();
            rag_hits_for_mode(mode)
                .into_iter()
                .filter(|h| {
                    q.is_empty()
                        || [&h.rel_path, &h.snippet, &h.tags]
                            .iter()
                            .any(|f| f.to_ascii_lowercase().contains(&q))
                })
                .map(|row| LiveRagHit {
                    row,
                    grant_name: "BreakUI Preview".into(),
                    folder_root: None,
                })
                .collect()
        };
        let (idx_val, idx_sub) = if !live {
            (hits.len().to_string(), "BreakUI preview dataset".to_owned())
        } else {
            let val = if scanning > 0 {
                format!("Scanning ({scanning})…")
            } else {
                indexed_passages.to_string()
            };
            let sub = if ready_folders > 0 {
                format!(
                    "{} across {} · FTS5 verified",
                    Format::plural(indexed_files, "file", "files"),
                    Format::plural(ready_folders, "folder", "folders")
                )
            } else {
                "SQLite FTS5 · zero fake entries".into()
            };
            (val, sub)
        };
        let (busy, show_archive) = (st.archive.active.is_some(), !locked && live);
        let archive_dis = !show_archive || busy || st.archive_prompt.is_some();
        let archive = match &st.archive_prompt {
            _ if !show_archive => None,
            _ if busy => {
                Some(UiSurface::quiet("Working on the folder archive…", cx).into_any_element())
            }
            Some(p) => Some(Self::render_archive_prompt(p, &grants, st, cx).into_any_element()),
            None if indexed_files == 0 => {
                let hint = "Export is available once an approved folder has indexed files.";
                Some(UiSurface::quiet(hint, cx).into_any_element())
            }
            None => None,
        };
        let (err_el, ex_el) = Self::render_rag_excerpt_and_error(&rag, false, cx);
        let archive_btns = [
            ("library-open-archive-btn", "Export .cloaklibrary", true),
            (
                "library-restore-archive-btn",
                "Restore .cloaklibrary",
                false,
            ),
        ]
        .map(|(id, label, export)| {
            let dis = archive_dis || (export && indexed_files == 0);
            let click = cx.listener(move |t, _, w, cx| t.open_archive_prompt(export, w, cx));
            Btn::of(id, label, Btn::Ghost, dis, click)
        });
        let show_media = self
            .service
            .platform_capabilities()
            .offline_media_search_pack
            && cloak_ui_kit::SHOW_BREAK_UI
            && live
            && !locked;
        let actions = Self::rag_actions(
            "library-rescan-folders-btn",
            narrow,
            locked || grants.is_empty(),
            cx,
        )
        .when(show_media, |bar| {
            let show =
                |t: &mut Self, cx: &mut Context<Self>| t.navigate_local_page(LocalPage::Media, cx);
            bar.child(Btn::v_ghost("library-media", "Search Media", show, cx))
        })
        .child(Btn::view(
            "library-renewal-report-btn",
            Format::pick(auditing, "Auditing…", "Renewal Report"),
            Btn::Ghost,
            locked || auditing,
            |t, cx| t.trigger_renewal_audit(cx),
            cx,
        ))
        .children(archive_btns);
        let first_use =
            grants.is_empty() && hits.is_empty() && raw_q.trim().is_empty() && scanning == 0;
        let empty_act = UiSurface::row_wrap()
            .child(Btn::v_primary(
                "library-empty-open-projects",
                "Manage Approved Folders",
                false,
                |t, cx| t.navigate_local_page(LocalPage::MemoryProjects, cx),
                cx,
            ))
            .into_any_element();
        let (hint, empty_act) = if first_use {
            let actions = UiSurface::col()
                .gap_3()
                .child(empty_act)
                .child(cloak_ui_kit::StepGuide::FILES.inline("library-steps", 0x548cfc));
            (
                "Start in Memory & Projects. Cloak indexes files on this device.",
                actions.into_any_element(),
            )
        } else {
            (
                "Grant a project folder in Memory & Projects or clear your search filter.",
                empty_act,
            )
        };
        let metrics = [
            (
                "Approved Folders",
                grants.len().to_string(),
                "Symlink-safe owner-scoped read".to_owned(),
            ),
            ("Indexed Passages", idx_val, idx_sub),
            (
                "Secret Guard",
                "Active".into(),
                ".env, .pem, .key excluded".into(),
            ),
        ];
        let empty_title = if live && scanning > 0 {
            "Indexing approved local folders…"
        } else if raw_q.trim().is_empty() {
            "No indexed local citations yet"
        } else {
            "No matching citations in approved local folders"
        };
        library_page_shell("local-library-page", self.window_id.clone())
            .child(
                PageHeader::new("Files & Search")
                    .subtitle("Cloak skips secret files and rechecks citations before sending.")
                    .right(actions)
                    .render(cx),
            )
            .children(archive)
            .when(media_unavailable, |el| {
                let dismiss = Btn::v_ghost(
                    "library-media-unavailable-dismiss",
                    "Dismiss",
                    |t, cx| t.update_local_ui(cx, |s| s.media_unavailable_notice = false),
                    cx,
                )
                .accessibility_label("Dismiss availability notice");
                el.child(
                    PostureBanner::new(NoticeTone::Neutral, "Local Media Search unavailable")
                        .body(
                            "Local Media Search is not available in this build. \
                             Search approved local folders here instead.",
                        )
                        .action(dismiss)
                        .render(cx)
                        .id("library-media-unavailable-banner"),
                )
            })
            .child(MetricStrip::tuples(metrics, cx))
            .children(err_el)
            .when(!failed.is_empty() && live, |el| {
                el.child(PostureBanner::note(
                    NoticeTone::SecurityOrange,
                    "Some Approved Folders Could Not Be Indexed",
                    failed.join(" · "),
                    cx,
                ))
            })
            .children(renewal_note.map(|msg| {
                PostureBanner::note(NoticeTone::LiveGreen, "Library Renewal Report", msg, cx)
            }))
            .children(ex_el)
            .children(filter_in.map(|inp| {
                SearchInput::labeled(
                    "library-rag-search-input",
                    &inp,
                    "Search the library",
                    None,
                    cx,
                )
            }))
            .when(searching && live, |el| {
                el.child(UiSurface::quiet("Searching approved local folders…", cx))
            })
            .child(render_virtual_or_empty(
                hits,
                ("library-rag-empty", empty_title, hint, Some(empty_act)),
                "library-rag-virtual",
                (76.0, 380.0),
                &scroll,
                cx,
                |_, hit, _, _, cx| Self::render_rag_hit_row(hit, cx),
            ))
    }

    fn render_rag_hit_row(hit: &LiveRagHit, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = &hit.row;
        let tags = if row.tags.is_empty() {
            String::new()
        } else {
            format!(" · {}", Format::end_truncate(&row.tags, 36))
        };
        let actions = [
            ("rag-verify-open-", "Verify", CitationAction::Inspect),
            ("rag-copy-cite-", "Copy Citation", CitationAction::Copy),
            ("rag-attach-cite-", "Attach", CitationAction::Attach),
        ];
        let btns = citation_actions(hit, &row.id, &actions, Self::handle_rag_hit_action, cx);
        let snip = Format::end_truncate(&row.snippet.replace('\n', " "), 120);
        vrow_line(
            format!("rag-row-{}", row.id),
            row.rel_path.clone(),
            format!("[{}]{tags} · {snip}", row.citation),
            btns,
            cx,
        )
    }

    pub(crate) fn render_local_media_page(
        &self,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_content_tools_observers(cx);
        let (locked, mode) = (self.session.read(cx).locked, self.break_ui_mode(cx));
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let scroll = ui.media_scroll.clone();
        #[cfg(windows)]
        let input = ui.rag_filter_input.clone();
        let grants = self.active_project_grants();
        let rag = self.sync_live_rag_state(&grants, None, mode, cx);
        let state = rag.read(cx);
        let items: Vec<_> = if mode != BreakUiMode::Normal {
            media_items_for_mode(mode)
                .into_iter()
                .map(MediaRowItem::Preview)
                .collect()
        } else if let Some(ranked) = &state.ranked {
            ranked.iter().cloned().map(MediaRowItem::Live).collect()
        } else {
            state
                .folders
                .values()
                .flat_map(|folder| match folder {
                    FolderIndexHandle::Ready {
                        media: (files, _), ..
                    } => files.as_slice(),
                    _ => &[],
                })
                .cloned()
                .map(MediaRowItem::Live)
                .collect()
        };
        let searching = state.media_job.active.is_some() && state.ranked.is_some();
        let os_note = match self.service.platform_capabilities().os {
            "macos" => "macOS: Apple Vision OCR + symlink-safe local PNG/WAV SHA-256 verification.",
            "windows" => {
                "Choose the offline pack, then describe a screenshot or sound. Open uses your Windows viewer."
            }
            _ => {
                "Linux: Local folder OCR + symlink-safe PNG/WAV SHA-256 verification (Apple Photos unavailable)."
            }
        };
        let (err_el, ex_el) = Self::render_rag_excerpt_and_error(&rag, true, cx);
        let disabled = locked || grants.is_empty();
        let page = library_page_shell("local-media-page", self.window_id.clone()).child(
            PageHeader::new("Local Media Search")
                .subtitle(os_note)
                .posture(
                    Format::plural(items.len(), "item", "items"),
                    PrivacyBadgeTone::LocalOnly,
                )
                .right(Self::rag_actions(
                    "media-rescan-folders-btn",
                    narrow,
                    disabled,
                    cx,
                ))
                .render(cx),
        );
        #[cfg(windows)]
        let page = page.when(!locked && mode == BreakUiMode::Normal, |page| {
            page.child(self.media_controls(&grants, &rag, input, cx))
        });
        page.children(err_el)
            .children(ex_el)
            .child(render_virtual_or_empty(
                items,
                (
                    "media-empty",
                    Format::pick(searching, "Searching media…", "No media to show"),
                    "Use an approved folder with PNG screenshots or short PCM WAV recordings. Rescan to refresh the list.",
                    None,
                ),
                "local-media-virtual",
                (76.0, 340.0),
                &scroll,
                cx,
                move |_, item, _, _, cx| match item {
                    MediaRowItem::Live(m) => {
                        let actions = [
                            #[cfg(windows)]
                            ("media-open-", "Open", CitationAction::Inspect),
                            ("media-attach-", "Attach", CitationAction::Attach),
                            ("media-verify-copy-", "Verify & Copy", CitationAction::Copy),
                        ];
                        let btns =
                            citation_actions(m, &m.id, &actions, Self::handle_media_action, cx);
                        vrow_line(
                            format!("media-row-{}", m.id),
                            Format::middle_truncate(&m.relative_path, if narrow { 28 } else { 56 }),
                            format!(
                                "{} · {} · sha256:{}",
                                m.kind,
                                Format::bytes(m.size_bytes),
                                Format::middle_truncate(&m.sha256, if narrow { 12 } else { 20 })
                            ),
                            btns,
                            cx,
                        )
                    }
                    MediaRowItem::Preview(m) => vrow_line(
                        format!("media-row-{}", m.id),
                        Format::middle_truncate(&m.filename, if narrow { 28 } else { 56 }),
                        Format::end_truncate(&m.summary, if narrow { 52 } else { 120 }),
                        UiSurface::quiet(format!("{} · {}", m.kind, Format::bytes(m.size_bytes)), cx),
                        cx,
                    ),
                },
            ))
    }
}
