use super::{Dir, RagError, is_excluded_dir_name, open_approved_folder};
use cap_primitives::fs::open_dir_nofollow;
use cap_std::fs::OpenOptions;
use std::{
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

const MAX_MEDIA_FILES: usize = 4_000;
const MAX_MEDIA_ENTRIES: usize = 40_000;
const MAX_MEDIA_DEPTH: usize = 32;

pub struct MediaCollection {
    root: Dir,
}
impl MediaCollection {
    pub fn open(root: &Path) -> Result<Self, RagError> {
        Ok(Self {
            root: open_approved_folder(root)?,
        })
    }
    fn open_subdir(&self, relative: &Path) -> io::Result<Dir> {
        let mut parent = self.root.try_clone()?;
        for n in relative.components() {
            let Component::Normal(seg) = n else {
                return Err(io::Error::other("Unsupported media path."));
            };
            parent = Dir::from_std_file(open_dir_nofollow(
                &parent.into_std_file(),
                Path::new(seg),
            )?);
        }
        Ok(parent)
    }
    pub fn paths(&self) -> io::Result<(Vec<String>, usize)> {
        let mut pending = vec![(PathBuf::new(), 0usize)];
        let mut files = vec![];
        let mut skipped = 0usize;
        let mut visited = 0usize;
        while let Some((relative, depth)) = pending.pop() {
            if visited >= MAX_MEDIA_ENTRIES || files.len() >= MAX_MEDIA_FILES {
                break;
            }
            let Ok(parent) = self.open_subdir(&relative) else {
                skipped += 1;
                continue;
            };
            let Ok(entries) = parent.entries() else {
                skipped += 1;
                continue;
            };
            for entry in entries {
                visited += 1;
                if visited > MAX_MEDIA_ENTRIES || files.len() >= MAX_MEDIA_FILES {
                    break;
                }
                let Ok(entry) = entry else {
                    skipped += 1;
                    continue;
                };
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    skipped += 1;
                    continue;
                };
                if is_excluded_dir_name(name) {
                    continue;
                }
                let path = relative.join(name);
                let Ok(meta) = parent.symlink_metadata(name) else {
                    skipped += 1;
                    continue;
                };
                if meta.file_type().is_symlink() {
                    continue;
                }
                #[cfg(windows)]
                if cap_std::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
                    continue;
                }
                if meta.is_dir() {
                    if depth < MAX_MEDIA_DEPTH {
                        pending.push((path, depth + 1));
                    } else {
                        skipped += 1;
                    }
                } else if meta.is_file() && supported(&path) {
                    files.push(path.to_string_lossy().replace('\\', "/"));
                }
            }
        }
        files.sort();
        Ok((files, skipped))
    }
    pub fn source(&self, relative: &str) -> io::Result<Vec<u8>> {
        let path = Path::new(relative);
        if !supported(path) || relative.contains(':') || !path.components().all(|p|matches!(p,Component::Normal(n) if n.to_str().is_some_and(|v|!is_excluded_dir_name(v)))){
            return Err(io::Error::other("Unsupported media source."));
        }
        let parent = match path.parent() {
            Some(ancestor) if !ancestor.as_os_str().is_empty() => self.open_subdir(ancestor)?,
            _ => self.root.try_clone()?,
        };
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use cap_std::fs::OpenOptionsExt;
            options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
        }
        let file = parent.open_with(
            path.file_name()
                .ok_or_else(|| io::Error::other("Missing filename."))?,
            &options,
        )?;
        let meta = file.metadata()?;
        #[cfg(windows)]
        if cap_std::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
            return Err(io::Error::other("Linked media is unavailable."));
        }
        const MAX: u64 = 32 * 1024 * 1024;
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX {
            return Err(io::Error::other("Media exceeds the 32 MB limit."));
        }
        let mut bytes = vec![];
        file.take(MAX + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != meta.len() || !valid_media(path, &bytes) {
            return Err(io::Error::other(
                "Choose PNG screenshots or short PCM WAV recordings.",
            ));
        }
        Ok(bytes)
    }
}
fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("png") || s.eq_ignore_ascii_case("wav"))
}
pub use crate::trust_bundle::sha256_hex as digest;
fn valid_media(path: &Path, b: &[u8]) -> bool {
    if path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("png"))
    {
        if b.len() < 24 || !b.starts_with(b"\x89PNG\r\n\x1a\n") || &b[12..16] != b"IHDR" {
            return false;
        }
        let w = u32::from_be_bytes(b[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(b[20..24].try_into().unwrap());
        return w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 16_000_000;
    }
    if b.len() < 12 || !b.starts_with(b"RIFF") || &b[8..12] != b"WAVE" {
        return false;
    }
    let mut pos = 12;
    let mut rate = 0u32;
    let mut data = 0usize;
    while pos + 8 <= b.len() {
        let tag = &b[pos..pos + 4];
        let len = u32::from_le_bytes(b[pos + 4..pos + 8].try_into().unwrap()) as usize;
        pos += 8;
        if len > b.len() - pos {
            return false;
        }
        if tag == b"fmt " && len >= 16 {
            let pcm = u16::from_le_bytes(b[pos..pos + 2].try_into().unwrap());
            if pcm != 1 {
                return false;
            }
            rate = u32::from_le_bytes(b[pos + 8..pos + 12].try_into().unwrap());
        }
        if tag == b"data" {
            data = data.saturating_add(len);
        }
        pos += len + (len % 2);
    }
    rate > 0 && data > 0 && data as u64 <= u64::from(rate) * 10
}

pub use crate::trust_bundle::sha256_file_hex as file_digest;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_walk_enforces_depth_bound() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let mut deep = root.clone();
        for i in 0..=(MAX_MEDIA_DEPTH + 2) {
            deep = deep.join(format!("d{i}"));
        }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(root.join("top.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        std::fs::write(deep.join("too-deep.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        let col = MediaCollection::open(&root).unwrap();
        let (paths, skipped) = col.paths().unwrap();
        assert_eq!(paths, vec!["top.png"]);
        assert!(skipped >= 1);
    }
}
