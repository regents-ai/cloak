// QA only. Measure the documented Windows file APIs used by Bare's realpath
// against the same public pack and request scratch in its real AppContainer.
use std::{
    env, fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
};

type Handle = isize;
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(
        path: *const u16,
        access: u32,
        share: u32,
        sa: usize,
        disposition: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn GetFinalPathNameByHandleW(file: Handle, path: *mut u16, length: u32, flags: u32) -> u32;
    fn CloseHandle(handle: Handle) -> i32;
}
fn last_error() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(-1)
}
fn measure(label: &str, path: &Path) {
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    for (open, access, share) in [
        ("realpath", 0, 0),
        ("attributes", 128, 7),
        ("read", 0x80000000, 7),
    ] {
        let file = unsafe { CreateFileW(name.as_ptr(), access, share, 0, 3, 0x02000080, 0) };
        if file == -1 {
            println!("probe target={label} open={open} error={}", last_error());
            continue;
        }
        let mut value = [0u16; 1024];
        let resolved = unsafe { GetFinalPathNameByHandleW(file, value.as_mut_ptr(), 1024, 0) };
        let error = if resolved == 0 { last_error() } else { 0 };
        println!("probe target={label} open={open} error=0 realpath-error={error}");
        if open == "realpath" {
            for (mode, flag) in [("nt", 2), ("no-volume", 4), ("opened-dos", 8)] {
                let length =
                    unsafe { GetFinalPathNameByHandleW(file, value.as_mut_ptr(), 1024, flag) };
                let error = if length == 0 { last_error() } else { 0 };
                println!("probe target={label} mode={mode} error={error}");
            }
        }
        unsafe { CloseHandle(file) };
    }
}
fn main() {
    let args: Vec<PathBuf> = env::args_os().map(PathBuf::from).collect();
    let pack = &args[2];
    let scratch = &args[3];
    for (label, file) in [
        ("entry", pack.join("search.cjs")),
        ("bare-fs", pack.join("node_modules/bare-fs/package.json")),
        ("request", scratch.join("request.json")),
        ("fixture", scratch.join("0")),
    ] {
        measure(label, &file);
        println!(
            "probe target={label} read-error={}",
            fs::read(file)
                .err()
                .and_then(|e| e.raw_os_error())
                .unwrap_or(0)
        );
    }
    if let Some(source) = env::var_os("CLOAK_MEDIA_QA_CONTAINER_SOURCE") {
        measure("native-container-storage", &PathBuf::from(source));
    }
    measure("pack", pack);
    measure("scratch", scratch);
    for (label, path) in [
        ("cloak", pack.parent()),
        ("regents", pack.ancestors().nth(2)),
        ("temp", scratch.parent()),
        ("local", pack.ancestors().nth(3)),
        ("appdata", pack.ancestors().nth(4)),
        ("profile", pack.ancestors().nth(5)),
    ] {
        if let Some(path) = path {
            measure(label, path);
        }
    }
    println!(
        "probe target=scratch write-error={}",
        fs::write(scratch.join("qa-write"), b"public fixture")
            .err()
            .and_then(|e| e.raw_os_error())
            .unwrap_or(0)
    );
}
