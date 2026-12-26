//! Cross-platform and Windows file-handoff verification for `cloak-dory`.
#![forbid(unsafe_code)]

use cloak_dory::{DoryLoops, Error, Model};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::Path;

const E_SZ: &str = "Dory file is incomplete or invalid (file size). Import the original BF16 GGUF.";

fn load(path: &Path, stop: bool) -> Result<Model, Error> {
    Model::load(File::open(path).unwrap(), DoryLoops::default(), &|| stop)
}
fn check_io(err: std::io::Error, kind: Option<ErrorKind>) {
    assert!(kind.is_none_or(|k| err.kind() == k));
    let e = Error::from(err);
    let t = e.to_string();
    let msg = "Cloak could not read Dory. Reconnect the drive or import the model again.";
    assert!(matches!(e, Error::Io(_)) && t == msg && !t.contains("sentinel"));
}
#[cfg(windows)]
fn open_win(path: &Path, write: bool, share: u32) -> File {
    use std::os::windows::fs::OpenOptionsExt;
    let mut opts = fs::OpenOptions::new();
    opts.read(true).write(write).share_mode(share);
    opts.open(path).unwrap()
}

#[test]
fn dory_file_handoff_paths_locks_and_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let mut dir = root.join("sentinel_模型_café_🚀_тест");
    (0..5).for_each(|i| dir.push(format!("seg_{i}_{}", "a".repeat(46))));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("dory 2.0 模型.gguf");
    assert!(file.to_string_lossy().chars().count() > 260);
    fs::write(&file, b"GGUF_partial").unwrap();
    #[cfg(windows)]
    {
        let lock = open_win(&file, true, 0);
        let err = File::open(&file).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(32));
        check_io(err, None);
        drop(lock);
    }

    let original = file.metadata().unwrap().permissions();
    let mut perms = original.clone();
    perms.set_readonly(true);
    fs::set_permissions(&file, perms).unwrap();
    assert!(matches!(load(&file, true), Err(Error::Cancelled)));
    let Err(error) = load(&file, false) else {
        panic!("Accepted an incomplete GGUF");
    };
    assert!(matches!(error, Error::Format("file size")));
    assert_eq!(error.to_string(), E_SZ);
    fs::set_permissions(&file, original).unwrap();
    #[cfg(windows)]
    {
        // FILE_SHARE_READ without FILE_SHARE_DELETE blocks unlink until the loader returns.
        let h = open_win(&file, false, 1);
        assert_eq!(fs::remove_file(&file).unwrap_err().raw_os_error(), Some(32));
        assert!(matches!(
            Model::load(h, DoryLoops::default(), &|| false),
            Err(Error::Format("file size"))
        ));
    }
    fs::remove_file(&file).unwrap();
    check_io(File::open(&file).unwrap_err(), Some(ErrorKind::NotFound));
    #[cfg(unix)]
    assert!(matches!(
        load(&root, false),
        Err(Error::Format("file size"))
    ));
    #[cfg(windows)]
    check_io(
        File::open(&root).unwrap_err(),
        Some(ErrorKind::PermissionDenied),
    );
}
