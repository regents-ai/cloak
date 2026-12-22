//! Pure GPUI action controller for Offline Datasets; all disk inspection, HTTPS staging,
//! atomic publishing, and removal live in `cloak_desktop_service::domains::runtime_packs`.

use super::*;
pub(crate) use cloak_desktop_service::domains::runtime_packs::{DATASETS, Dataset, DatasetDisk};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(crate) enum DatasetAction {
    Level(u8),
    Download(u8),
    Cancel,
    Open,
    Remove,
}

/// Fetches in-memory mock responses for GPUI `fixture-pilot` sessions only.
pub(super) async fn fetch_fixture_dataset_bodies(
    ds: &Dataset,
    root: &Path,
    level: u8,
    fixture: Arc<dyn http_client::HttpClient>,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    use smol::io::AsyncReadExt as _;
    let urls = ds.missing_urls(root, level)?;
    let mut out = BTreeMap::new();
    for url in urls {
        let reply = fixture
            .get(&url, Default::default(), false)
            .await
            .map_err(|e| e.to_string())?;
        let (parts, mut body) = reply.into_parts();
        if parts.status.as_u16() != 200 {
            return Err("Dataset unavailable.".into());
        }
        let mut bytes = Vec::new();
        body.read_to_end(&mut bytes)
            .await
            .map_err(|e| e.to_string())?;
        out.insert(url, bytes);
    }
    Ok(out)
}

impl WindowRuntimePacksState {
    pub(super) fn finish_dataset(&mut self, ds: &Dataset, root: &Path, result: Result<(), String>) {
        self.dataset_installed.insert(ds.id, ds.scan(root));
        self.statuses.remove(ds.id);
        if let Err(err) = result {
            self.statuses.insert(ds.id, RuntimePackStatus::Error(err));
        }
    }
}

impl WorkspaceWindow {
    pub(crate) fn dataset_action(
        &mut self,
        ds: &'static Dataset,
        action: DatasetAction,
        cx: &mut Context<Self>,
    ) {
        use DatasetAction::*;
        let id = ds.id;
        let root = self.service.data_dir();
        if matches!(action, Cancel) {
            RuntimePacksGlobal::update_existing(cx, &self.window_id, |st| st.request_cancel(id));
            return self.set_local_status_notice(format!("Cancelled {} download.", ds.name), cx);
        }
        if let Download(level) = action {
            if self.require_local_downloads_allowed(cx) {
                let spec = RuntimePackSpec {
                    id,
                    title: ds.name,
                    group: RuntimePackGroup::LocalAi,
                    size_bytes: ds.files.iter().map(|f| f.bytes).sum(),
                    requires_tor: false,
                    note: ds.subtitle_pc,
                };
                self.start_pack_job(spec, PackRequest::Dataset(ds, level), cx);
            }
            return;
        }
        if self.is_any_break_ui_active(cx)
            || self.service.has_external_readonly_host()
            || !self.service.snapshot().is_ok_and(|s| !s.locked)
            || RuntimePacksGlobal::pack_in_use(&root, id, cx)
        {
            return;
        }
        let result = match action {
            Open => ds.folder(&root).and_then(|dir| {
                if !ds.scan(&root).complete {
                    return Err(format!("{} files are missing. Rescan the disk.", ds.name));
                }
                cx.open_with_system(&dir);
                Ok(())
            }),
            Remove => ds.remove_from(&root),
            Level(n) => ds.set_level(&root, n),
            _ => unreachable!(),
        };
        RuntimePacksGlobal::update_win(cx, &self.window_id, |st| {
            if matches!(action, Remove) && result.is_ok() {
                st.last_notice = Some(format!("Removed {}.", ds.name));
            }
            st.finish_dataset(ds, &root, result)
        });
        cx.notify();
    }
}
