use super::*;
use anyhow::{Context as _, ensure};
use cloak_desktop_service::domains::host_fs_ops::{
    install_windows_media_pack, run_windows_media_rank, verify_windows_media_pack,
};

const FILES: &str = include_str!("../../../../../../media-worker/pack-windows.files.sha256");
const PIN: &str = include_str!("../../../../../../media-worker/pack-windows.sha256");
const LAUNCH: &str = include_str!("../../../../../packaging/assets/windows/media-appcontainer.ps1");
const INVALID: &str = "Choose the complete Windows offline media pack.";

fn rank(
    pack: PathBuf,
    files: Vec<IndexedMediaEntry>,
    query: String,
    current: impl Fn() -> bool,
) -> anyhow::Result<Vec<IndexedMediaEntry>> {
    let mut sources = BTreeMap::new();
    let mut items = Vec::with_capacity(files.len());
    for (i, file) in files.into_iter().enumerate() {
        ensure!(current(), "Folder access changed.");
        let target = CitationTarget::Media(file.clone());
        let source = verify_citation(&target, false).map_err(anyhow::Error::msg)?;
        let id = i.to_string();
        items.push((id.clone(), source));
        sources.insert(id, file);
    }
    let ranked_ids = run_windows_media_rank(&pack, &query, items, LAUNCH, &current)
        .map_err(anyhow::Error::msg)?;
    let bad = "Incomplete search results. Try again.";
    let mut ranked = Vec::with_capacity(ranked_ids.len());
    for id in ranked_ids {
        ranked.push(sources.remove(&id).context(bad)?);
    }
    ensure!(sources.is_empty() && current(), bad);
    Ok(ranked)
}

impl WorkspaceWindow {
    pub(super) fn media_controls(
        &self,
        grants: &[ProjectGrant],
        rag: &Entity<LibraryRagState>,
        input: Option<Entity<InputState>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let busy = rag.read(cx).media_job.active.is_some();
        let label = Format::pick(busy, "Working…", "Choose offline media pack");
        let choose = Btn::view(
            "media-choose-pack",
            label,
            Btn::Ghost,
            busy,
            |t, cx| t.media_job(None, cx),
            cx,
        );
        let mut buttons = UiSurface::row_wrap().child(choose);
        let ready = self.service.data_dir().join("qvac-media-v1").is_dir();
        let empty = read_input_raw(&input, cx).trim().is_empty();
        for grant in grants {
            let Some(FolderIndexHandle::Ready {
                media: (files, _), ..
            }) = rag.read(cx).folders.get(&grant.id)
            else {
                continue;
            };
            let id = format!("media-search-{}", grant.id);
            let label = format!("Search {}", grant.name);
            let disabled = busy || empty || !ready || files.is_empty();
            let grant = grant.clone();
            buttons = buttons.child(Btn::v_primary(
                id,
                label,
                disabled,
                move |t, cx| t.media_job(Some(grant.clone()), cx),
                cx,
            ));
        }
        UiSurface::col()
            .child(UiSurface::input_bar("media-query", input.as_ref(), buttons))
            .when(!ready, |col| {
                col.child(UiSurface::quiet(
                    "Choose an offline media pack to search your approved folders.",
                    cx,
                ))
            })
    }

    fn media_job(&self, grant: Option<ProjectGrant>, cx: &mut Context<Self>) {
        let Some(generation) = self.library_session(cx) else {
            return;
        };
        let rag = library_rag_entity(&self.window_id, cx);
        let service = self.service.clone();
        let pack = service.data_dir().join("qvac-media-v1");
        let ui = local_ui_entity(&self.window_id, cx);
        let query = read_input_raw(&ui.read(cx).rag_filter_input, cx);
        let picker = grant
            .is_none()
            .then(|| pick_path(cx, true, "Choose the Windows offline media pack"));
        let searching = picker.is_none();
        let (job, active) = rag.update(cx, |st, _| {
            st.ranked = searching.then(Vec::new);
            st.media_job.begin()
        });
        let (files, skipped) = match grant.as_ref().and_then(|g| rag.read(cx).folders.get(&g.id)) {
            Some(FolderIndexHandle::Ready { media, .. }) => media.clone(),
            _ => Default::default(),
        };
        let task = cx.background_spawn(async move {
            let current = || {
                active.load(Ordering::Acquire)
                    && service
                        .snapshot()
                        .is_ok_and(|s| !s.locked && s.service_generation == generation)
                    && grant
                        .as_ref()
                        .is_none_or(|g| service.workspace_agent_snapshot().grants.contains(g))
            };
            if let Some(picker) = picker {
                let Some(src) = picker.await? else {
                    return Ok((None, "Selection cancelled.".to_owned()));
                };
                install_windows_media_pack(
                    &src,
                    &service.data_dir(),
                    &pack,
                    (FILES, PIN, INVALID),
                    &active,
                    current,
                )
                .map_err(anyhow::Error::msg)?;
                return Ok((None, "Offline media pack verified.".to_owned()));
            }
            ensure!(
                !files.is_empty() && !query.trim().is_empty(),
                "Choose a folder and enter a search."
            );
            verify_windows_media_pack(&pack, None, (FILES, PIN, INVALID), &active)
                .map_err(anyhow::Error::msg)?;
            let rows = rank(pack, files, query, current)?;
            let count = Format::plural(rows.len(), "file", "files");
            Ok((Some(rows), format!("Ranked {count}. Skipped {skipped}.")))
        });
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let result: anyhow::Result<_> = task.await;
            let _ = weak.update(cx, |this, cx| {
                if rag.read(cx).media_job.gen_id != job
                    || this.library_session(cx) != Some(generation)
                {
                    return;
                }
                let (rows, message) = result
                    .unwrap_or_else(|e| (searching.then(Vec::new), format!("Media error. {e}")));
                rag.update(cx, |st, _| {
                    st.media_job.cancel();
                    st.ranked = rows;
                });
                this.set_local_status_notice(message, cx);
            });
        })
        .detach();
    }
}
