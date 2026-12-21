use super::*;
use anyhow::{Context as _, ensure};
use cloak_core::rag::media::file_digest;
use std::os::windows::process::CommandExt;

const FILES: &str = include_str!("../../../../../../media-worker/pack-windows.files.sha256");
const PIN: &str = include_str!("../../../../../../media-worker/pack-windows.sha256");
const LAUNCH: &str = include_str!("../../../../../packaging/assets/windows/media-appcontainer.ps1");
const INVALID: &str = "Choose the complete Windows offline media pack.";

fn verify(pack: &Path, copy: Option<&Path>, active: &AtomicBool) -> anyhow::Result<()> {
    let manifest = pack.join("files.sha256");
    let mut expected = BTreeMap::from([(manifest.clone(), PIN.trim())]);
    for line in FILES.lines() {
        let (hash, name) = line.split_once("  ").context(INVALID)?;
        expected.insert(pack.join(name), hash);
    }
    reject_windows_reparse_points(&manifest, INVALID).map_err(anyhow::Error::msg)?;
    ensure!(fs::metadata(manifest)?.len() <= 2 << 20, INVALID);
    let mut dirs = vec![pack.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            ensure!(active.load(Ordering::Acquire), "Cancelled");
            reject_windows_reparse_points(&path, INVALID).map_err(anyhow::Error::msg)?;
            if path.is_dir() && expected.keys().any(|p| p.starts_with(&path)) {
                dirs.push(path);
                continue;
            }
            let hash = expected.remove(&path).context(INVALID)?;
            ensure!(path.is_file() && file_digest(&path)? == hash, INVALID);
            if let Some(dest) = copy {
                let target = dest.join(path.strip_prefix(pack)?);
                fs::create_dir_all(target.parent().context(INVALID)?)?;
                fs::copy(path, target)?;
            }
        }
    }
    ensure!(expected.is_empty(), INVALID);
    Ok(())
}

fn rank(
    pack: PathBuf,
    files: Vec<IndexedMediaEntry>,
    query: String,
    current: impl Fn() -> bool,
) -> anyhow::Result<Vec<IndexedMediaEntry>> {
    let scratch = tempfile::tempdir()?;
    let dir = scratch.path();
    let mut sources = BTreeMap::new();
    for (i, file) in files.into_iter().enumerate() {
        ensure!(current(), "Folder access changed.");
        let target = CitationTarget::Media(file.clone());
        let source = verify_citation(&target, false).map_err(anyhow::Error::msg)?;
        fs::write(dir.join(i.to_string()), source)?;
        sources.insert(i.to_string(), file);
    }
    let ids = sources.keys().collect::<Vec<_>>();
    let request = serde_json::json!({"query": query, "ids": ids, "cached": {}, "retain": []});
    fs::write(dir.join("request.json"), serde_json::to_vec(&request)?)?;
    let system = PathBuf::from(std::env::var_os("SystemRoot").context("Windows unavailable")?);
    let shell = system.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let keys = [
        "SystemRoot",
        "WINDIR",
        "TEMP",
        "TMP",
        "LOCALAPPDATA",
        "USERPROFILE",
        "ProgramFiles",
    ];
    let mut child = std::process::Command::new(shell)
        .args(["-NoProfile", "-NonInteractive", "-Command", LAUNCH])
        .creation_flags(0x08000000)
        .env_clear()
        .envs(
            keys.into_iter()
                .filter_map(|k| std::env::var_os(k).map(|v| (k, v))),
        )
        .env("CLOAK_MEDIA_PACK", pack)
        .env("CLOAK_MEDIA_SCRATCH", dir)
        .spawn()?;
    while child.try_wait()?.is_none() {
        if !current() {
            child.kill()?;
            child.wait()?;
            anyhow::bail!("Folder access changed.");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let status = child.wait()?;
    if status.code() == Some(36) {
        anyhow::bail!(
            "Offline media search stopped on Windows Server. Search indexed text in Library or open the collection on Windows 11."
        );
    }
    ensure!(
        status.success(),
        "Windows couldn’t finish the offline search."
    );
    let bad = "Incomplete search results. Try again.";
    let data = read_bounded_regular_file_if_present(&dir.join("result.json"), 32 << 20, bad)?;
    let result: serde_json::Value = serde_json::from_slice(&data.context(bad)?)?;
    let mut ranked = Vec::new();
    for item in result["ranked"].as_array().context(bad)? {
        ensure!(item["score"].as_f64().is_some(), bad);
        ranked.push(
            sources
                .remove(item["id"].as_str().context(bad)?)
                .context(bad)?,
        );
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
        UiSurface::input_bar("media-query", input.as_ref(), buttons)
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
                ensure!(current(), "Cancelled");
                let stage = tempfile::tempdir_in(service.data_dir())?;
                let install = !pack.exists();
                verify(&src, install.then_some(stage.path()), &active)?;
                verify(if install { stage.path() } else { &pack }, None, &active)?;
                ensure!(current(), "Cancelled");
                if install {
                    fs::rename(stage.path(), &pack)?;
                }
                return Ok((None, "Offline media pack verified.".to_owned()));
            }
            ensure!(
                !files.is_empty() && !query.trim().is_empty(),
                "Choose a folder and enter a search."
            );
            verify(&pack, None, &active)?;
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
