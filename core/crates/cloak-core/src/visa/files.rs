//! Use Taskmarket's staging checks without retaining the owner's source path.
use super::{invalid, key};
use crate::storage::reject_symlink_path;
use crate::taskmarket::{stage_and_check_artifact_bytes_with_options, verify_approval_freshness};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MAX_STAGE_TOTAL_BYTES: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
pub struct Selection {
    pub name: String,
    pub mime: String,
    pub bytes: String,
}

fn guess_mime_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("txt") => "text/plain",
        Some("md" | "markdown") => "text/markdown",
        Some("json") => "application/json",
        Some("csv") => "text/csv",
        Some("yaml" | "yml") => "text/yaml",
        Some("toml") => "application/toml",
        Some("xml") => "application/xml",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        _ => "application/octet-stream",
    }
}

/// Reads owner-selected local files without following symlinks and encodes them for `Command::Stage`.
pub fn read_selections_from_paths(paths: &[PathBuf]) -> io::Result<Vec<Selection>> {
    if paths.is_empty() {
        return Err(invalid("Choose files to stage."));
    }
    let mut remaining = MAX_STAGE_TOTAL_BYTES;
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        reject_symlink_path(path)
            .map_err(|_| invalid("Choose ordinary files without symbolic links."))?;
        let meta = std::fs::symlink_metadata(path)
            .map_err(|_| invalid("Could not read one of the selected files."))?;
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            return Err(invalid("Invalid file name."));
        };
        if !meta.is_file() || name.starts_with('.') || meta.len() > remaining as u64 {
            return Err(invalid(
                "Choose ordinary non-hidden files totaling under 8 MB.",
            ));
        }
        let raw = std::fs::read(path)
            .map_err(|_| invalid("Could not read one of the selected files."))?;
        remaining = remaining
            .checked_sub(raw.len())
            .ok_or_else(|| invalid("Keep files under 8 MB in total."))?;
        out.push(Selection {
            name: name.to_owned(),
            mime: guess_mime_type(path).to_owned(),
            bytes: STANDARD.encode(&raw),
        });
    }
    Ok(out)
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Artifact {
    pub name: String,
    pub mime: String,
    pub digest: String,
    pub size: usize,
    pub scrubbed: bool,
    pub flagged: bool,
    pub content: String,
}

impl Artifact {
    pub fn redact(&mut self) {
        self.content.clear();
    }

    pub fn for_submission(&self, private_terms: &[String]) -> io::Result<serde_json::Value> {
        if !self.review()? {
            return Err(invalid(
                "Remove flagged or unscanned files before submitting.",
            ));
        }
        let bytes = STANDARD
            .decode(&self.content)
            .map_err(|_| invalid("Restage the saved files."))?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| invalid("Only files Cloak can check as text can be submitted."))?;
        for value in [self.name.as_str(), text] {
            let review = crate::app_platform::guard_untrusted_text(
                value,
                8 * 1024 * 1024,
                private_terms,
                &[],
            );
            if !review.allowed || review.scrubbed_entity_count > 0 {
                return Err(invalid("Remove sensitive data from the file and its name."));
            }
        }
        Ok(serde_json::json!({
            "name": self.name,
            "mime_type": self.mime,
            "content_base64": self.content
        }))
    }

    pub fn review(&self) -> io::Result<bool> {
        let bytes = STANDARD
            .decode(&self.content)
            .map_err(|_| invalid("Restage this file."))?;
        if bytes.len() != self.size || hex::encode(Sha256::digest(bytes)) != self.digest {
            return Err(invalid("The staged file changed. Select it again."));
        }
        Ok(!self.flagged)
    }
}

pub(crate) fn stage(
    data_dir: &Path,
    project: Option<Uuid>,
    task: &str,
    items: Vec<Selection>,
) -> io::Result<Vec<Artifact>> {
    let mut remaining: usize = 8 * 1024 * 1024;
    let mut files = Vec::new();
    let folder = data_dir.join("visa/staging").join(key(project));
    reject_symlink_path(&folder)?;
    for selection in items {
        let raw = STANDARD
            .decode(&selection.bytes)
            .map_err(|_| invalid("Unreadable file."))?;
        remaining = remaining
            .checked_sub(raw.len())
            .ok_or_else(|| invalid("Keep files under 8 MB in total."))?;
        let name = &selection.name;
        if Path::new(name).file_name().and_then(|s| s.to_str()) != Some(name)
            || name.starts_with('.')
            || name.contains('\\')
            || name.len() > 255
            || files.iter().any(|f: &Artifact| f.name == *name)
        {
            return Err(invalid(
                "Choose distinct file names without folders or hidden files.",
            ));
        }
        let staged = stage_and_check_artifact_bytes_with_options(
            &folder,
            task,
            &raw,
            name,
            &selection.mime,
            "final",
            &[],
            &[],
            &[],
            true,
        )
        .map_err(|_| invalid("Could not stage the file for this task."))?;
        let checked = verify_approval_freshness(&staged, &staged.frozen_sha256);
        // Only the just-created working copy is removed. The sealed journal owns the result.
        std::fs::remove_file(&staged.staged_path)?;
        let bytes = checked.map_err(|_| invalid("File changed during review. Select it again."))?;
        files.push(Artifact {
            name: selection.name,
            mime: selection.mime,
            digest: staged.frozen_sha256,
            size: bytes.len(),
            scrubbed: staged.metadata_scrubbed.is_some_and(|m| m.scrubbed),
            flagged: !staged.leak_scan.passed || staged.leak_scan.binary_unscanned,
            content: STANDARD.encode(bytes),
        });
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn stage_valid_text_file_and_detect_tampering() {
        let dir = tempdir().unwrap();
        let payload = STANDARD.encode(b"Clean summary text for public task.\n");
        let staged = stage(
            dir.path(),
            None,
            "task-1",
            vec![Selection {
                name: "summary.txt".into(),
                mime: "text/plain".into(),
                bytes: payload,
            }],
        )
        .unwrap();
        assert_eq!(staged.len(), 1);
        assert!(staged[0].review().unwrap());
        assert!(staged[0].for_submission(&[]).is_ok());

        let mut tampered = staged[0].clone();
        tampered.content = STANDARD.encode(b"Tampered text");
        assert!(tampered.review().is_err());
    }

    #[test]
    fn stage_rejects_traversal_hidden_and_duplicates() {
        let dir = tempdir().unwrap();
        let b = STANDARD.encode(b"hello");
        for bad in ["../escape.txt", ".hidden", "dir\\a.txt"] {
            assert!(
                stage(
                    dir.path(),
                    None,
                    "t1",
                    vec![Selection {
                        name: bad.into(),
                        mime: "text/plain".into(),
                        bytes: b.clone(),
                    }],
                )
                .is_err()
            );
        }
        assert!(
            stage(
                dir.path(),
                None,
                "t1",
                vec![
                    Selection {
                        name: "a.txt".into(),
                        mime: "text/plain".into(),
                        bytes: b.clone(),
                    },
                    Selection {
                        name: "a.txt".into(),
                        mime: "text/plain".into(),
                        bytes: b,
                    },
                ],
            )
            .is_err()
        );
    }

    #[test]
    fn for_submission_blocks_private_terms() {
        let dir = tempdir().unwrap();
        let payload = STANDARD.encode(b"Internal codename ProjectNebula report\n");
        let staged = stage(
            dir.path(),
            None,
            "task-2",
            vec![Selection {
                name: "report.txt".into(),
                mime: "text/plain".into(),
                bytes: payload,
            }],
        )
        .unwrap();
        assert!(
            staged[0]
                .for_submission(&["ProjectNebula".to_string()])
                .is_err()
        );
    }
}
