//! Bundled offline dataset catalog, read-only disk inspection, atomic staging, and publishing.

use super::PackDiskStatus;
use crate::domains::host_fs_ops::{reject_windows_reparse_points, safe_regular_file_size};
use cloak_core::app_platform::read_bounded_json;
use cloak_core::build_https_download_client;
use cloak_core::models::OFFLINE_DATASETS_JSON;
use cloak_core::storage::{
    create_new_owner_only_file, make_owner_only_dir, reject_symlink_path,
    write_owner_only_atomically,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

pub static DATASETS: LazyLock<Vec<Dataset>> =
    LazyLock::new(|| serde_json::from_str(OFFLINE_DATASETS_JSON).expect("offline dataset catalog"));

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dataset {
    pub id: &'static str,
    pub name: &'static str,
    pub subtitle_pc: &'static str,
    pub website_url: String,
    pub searchable: bool,
    pub files: Vec<DatasetFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatasetFile {
    pub installed_name: String,
    pub url: String,
    pub bytes: u64,
    pub min_level: u8,
    pub extract_tar_gz: bool,
}

#[derive(Clone, Default)]
pub struct DatasetDisk {
    pub level: Option<u8>,
    pub installed: usize,
    pub complete: bool,
}

impl DatasetFile {
    fn size_path(&self, dir: &Path) -> PathBuf {
        dir.join(format!(".{}.size", self.installed_name))
    }

    fn installed(&self, dir: &Path) -> bool {
        let Ok(size) = read_bounded_json(&self.size_path(dir), 24) else {
            return false;
        };
        !self.extract_tar_gz
            && safe_regular_file_size(&dir.join(&self.installed_name))
                == Some(size.unwrap_or(self.bytes))
    }
}

impl Dataset {
    pub fn folder(&self, root: &Path) -> Result<PathBuf, String> {
        let dir = root.join("offline-data").join(self.id);
        reject_symlink_path(&dir).map_err(|e| e.to_string())?;
        reject_windows_reparse_points(&dir, "The dataset folder was redirected.")?;
        Ok(dir)
    }

    pub fn scan(&self, root: &Path) -> DatasetDisk {
        let Ok(dir) = self.folder(root) else {
            return DatasetDisk::default();
        };
        let level = read_bounded_json(&dir.join(".level"), 8).ok().flatten();
        let target = level.unwrap_or(1);
        let selected = self.files.iter().filter(|f| f.min_level <= target);
        let total = selected.clone().count();
        let installed = selected.filter(|f| f.installed(&dir)).count();
        DatasetDisk {
            level,
            installed,
            complete: installed > 0 && installed == total,
        }
    }

    pub fn missing_urls(&self, root: &Path, level: u8) -> Result<Vec<String>, String> {
        let dir = self.folder(root)?;
        Ok(self
            .files
            .iter()
            .filter(|f| f.min_level <= level && !f.installed(&dir))
            .map(|f| f.url.clone())
            .collect())
    }

    pub fn set_level(&self, root: &Path, level: u8) -> Result<(), String> {
        let dir = self.folder(root)?;
        make_owner_only_dir(&dir).map_err(|e| e.to_string())?;
        write_owner_only_atomically(&dir.join(".level"), level.to_string().as_bytes())
            .map_err(|e| e.to_string())
    }

    pub fn remove_from(&self, root: &Path) -> Result<(), String> {
        let dir = self.folder(root)?;
        let paths = self
            .files
            .iter()
            .flat_map(|f| [dir.join(&f.installed_name), f.size_path(&dir)]);
        for path in paths.chain([dir.join(".level")]) {
            reject_symlink_path(&path).map_err(|e| e.to_string())?;
            if path.is_file() {
                fs::remove_file(path).map_err(|e| e.to_string())?;
            }
        }
        if fs::read_dir(&dir)
            .map_err(|e| e.to_string())?
            .next()
            .is_none()
        {
            fs::remove_dir(&dir).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub async fn stage(
        &self,
        root: PathBuf,
        level: u8,
        fixture_bodies: Option<BTreeMap<String, Vec<u8>>>,
        tx: smol::channel::Sender<PackDiskStatus>,
    ) -> Result<tempfile::TempDir, String> {
        let dir = self.folder(&root)?;
        make_owner_only_dir(&dir).map_err(|e| e.to_string())?;
        let stage = tempfile::tempdir_in(&dir).map_err(|e| e.to_string())?;
        let missing: Vec<&DatasetFile> = self
            .files
            .iter()
            .filter(|f| f.min_level <= level && !f.installed(&dir))
            .collect();
        let total_bytes: u64 = missing.iter().map(|f| f.bytes).sum();
        let (mut bytes_done, mut last) = (0u64, Instant::now());
        let client = if fixture_bodies.is_none() {
            Some(
                build_https_download_client(Duration::from_secs(30), None, None, None)
                    .map_err(|e| e.to_string())?,
            )
        } else {
            None
        };
        for file in missing {
            let mut part = create_new_owner_only_file(&stage.path().join(&file.installed_name))
                .map_err(|e| e.to_string())?;
            let start = bytes_done;
            let expected: u64;
            if let Some(map) = &fixture_bodies {
                let bytes = map
                    .get(&file.url)
                    .ok_or_else(|| "Dataset unavailable.".to_owned())?;
                expected = bytes.len() as u64;
                if expected == 0 {
                    return Err("File size mismatch.".into());
                }
                part.write_all(bytes).map_err(|e| e.to_string())?;
                bytes_done += expected;
                let _ = tx.try_send(PackDiskStatus::Downloading {
                    bytes_done,
                    total_bytes,
                    via_tor: false,
                });
            } else {
                let mut response = client
                    .as_ref()
                    .expect("download client")
                    .get(&file.url)
                    .send()
                    .await
                    .map_err(|e| e.to_string())?;
                if response.status().as_u16() != 200 {
                    return Err("Dataset unavailable.".into());
                }
                expected = response.content_length().unwrap_or(file.bytes);
                while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
                    bytes_done += chunk.len() as u64;
                    if bytes_done - start > expected {
                        return Err("Dataset exceeds its listed size.".into());
                    }
                    part.write_all(&chunk).map_err(|e| e.to_string())?;
                    if bytes_done == chunk.len() as u64
                        || last.elapsed() >= Duration::from_millis(100)
                    {
                        let _ = tx.try_send(PackDiskStatus::Downloading {
                            bytes_done,
                            total_bytes,
                            via_tor: false,
                        });
                        last = Instant::now();
                    }
                }
                if expected == 0 || bytes_done - start != expected {
                    return Err("File size mismatch.".into());
                }
            }
            write_owner_only_atomically(
                &file.size_path(stage.path()),
                expected.to_string().as_bytes(),
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(stage)
    }

    pub fn publish(&self, root: &Path, stage: tempfile::TempDir) -> Result<(), String> {
        let dir = self.folder(root)?;
        for file in &self.files {
            let src = stage.path().join(&file.installed_name);
            if src.is_file() {
                fs::rename(src, dir.join(&file.installed_name)).map_err(|e| e.to_string())?;
                fs::rename(file.size_path(stage.path()), file.size_path(&dir))
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}
