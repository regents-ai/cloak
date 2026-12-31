//! macOS fresh-launch "Move to Applications" prompt, atomic installation, relaunch,
//! and mounted disk image ejection (parity with `0.11.12` `MoveToApplications.swift`).

use std::path::{Path, PathBuf};

/// Returns `true` when `bundle_path` is an installed-style `.app` launched from a disk image,
/// App Translocation, `~/Downloads`, or `~/Desktop` rather than Applications or a build directory.
pub fn should_prompt_move_to_applications(bundle_path: &Path, home_dir: &Path) -> bool {
    if bundle_path.extension().and_then(|e| e.to_str()) != Some("app") {
        return false;
    }
    let path = bundle_path.to_string_lossy();
    let home = home_dir.to_string_lossy();
    let home_clean = home.trim_end_matches('/');
    let user_apps = format!("{home_clean}/Applications/");
    if path.starts_with("/Applications/") || path.starts_with(&user_apps) {
        return false;
    }
    const DEV_MARKERS: &[&str] = &[
        "/app/build/",
        "/.build/",
        "/DerivedData/",
        "/Build/Products/",
        "/repos/",
        "/desktop/build/",
        "/target/",
    ];
    if DEV_MARKERS.iter().any(|marker| path.contains(marker)) {
        return false;
    }
    let downloads = format!("{home_clean}/Downloads/");
    let desktop = format!("{home_clean}/Desktop/");
    path.starts_with("/Volumes/")
        || path.contains("/AppTranslocation/")
        || path.starts_with(&downloads)
        || path.starts_with(&desktop)
}

/// Returns the mounted Cloak DMG volume path if `bundle_path` sits directly inside a
/// mounted `/Volumes/Cloak` or `/Volumes/Regents Cloak*` volume.
pub fn mounted_cloak_volume_for(bundle_path: &Path) -> Option<PathBuf> {
    let path_str = bundle_path.to_string_lossy();
    if !path_str.starts_with("/Volumes/") {
        return None;
    }
    let parent = bundle_path.parent()?;
    let vol_name = parent.file_name()?.to_str()?;
    (vol_name == "Cloak" || vol_name.starts_with("Cloak ") || vol_name.starts_with("Regents Cloak"))
        .then(|| parent.to_path_buf())
}

/// Prompts on macOS to move a non-dev `Cloak.app` launched from a DMG / Downloads / Desktop /
/// App Translocation into Applications, relaunching the installed copy and ejecting the DMG.
///
/// Returns `true` iff the move succeeded and relaunch was spawned (caller should exit immediately).
/// Declining leaves zero extra copies and returns `false`.
pub fn prompt_move_to_applications_if_needed(is_dev: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_impl::prompt_if_needed(is_dev)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = is_dev;
        false
    }
}

#[cfg(target_os = "macos")]
pub fn verify_signature(app: &Path, cdhash: Option<&str>) -> Result<(), String> {
    use crate::macos::MACOS_BUNDLE_ID_PROD;
    use std::process::{Command, Stdio};
    let mut requirement = format!(
        "anchor apple generic and identifier \"{MACOS_BUNDLE_ID_PROD}\" and certificate leaf[subject.OU] = \"367G3Z7G3J\" \
         and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"
    );
    if let Some(hash) = cdhash {
        requirement.push_str(&format!(" and cdhash H\"{hash}\""));
    }
    let verified = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(format!("-R={requirement}"))
        .arg(app)
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success());
    if verified {
        Ok(())
    } else {
        Err("Cloak’s app signature doesn’t match the release.".into())
    }
}

#[cfg(target_os = "macos")]
pub use macos_impl::{copy_bundle, install_staged};

#[cfg(target_os = "macos")]
mod macos_impl {
    use super::{mounted_cloak_volume_for, should_prompt_move_to_applications};
    use crate::macos::cf::{CfRef, CfStr};
    use crate::macos::objc::{
        PoolGuard, alloc_init, cls, msg_i8_ptr, msg_void_i8, ns_string_to_rust, sel, send_isize,
        send_ptr, send_ptr_ptr, send_void, send_void_bool, set_cf_str,
    };
    use crate::macos::{objc_method, objc_release};
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use std::ffi::{c_char, c_int, c_void};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::ptr;

    const SUPPRESS_KEY: &str = "suppressMoveToApplications";
    const NS_ALERT_STYLE_WARNING: isize = 0;
    const NS_ALERT_STYLE_INFORMATIONAL: isize = 1;
    const NS_ALERT_FIRST_BUTTON_RETURN: isize = 1000;
    const NS_CONTROL_STATE_ON: isize = 1;
    const NS_APPLICATION_ACTIVATION_POLICY_REGULAR: isize = 0;
    const RTLD_LAZY: c_int = 1;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    objc_method!(fn msg_void_isize(val: isize));
    objc_method!(fn msg_i8_isize(val: isize) -> i8);
    objc_method!(fn msg_void_i8_ptr(flag: i8, key: *const c_void));

    fn user_home_dir() -> Option<PathBuf> {
        std::env::var_os("HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }

    fn current_bundle_path() -> Option<PathBuf> {
        let bundle_cls = cls(c"NSBundle");
        if !bundle_cls.is_null() {
            let main_bundle = unsafe { send_ptr(bundle_cls, c"mainBundle") };
            if !main_bundle.is_null() {
                let path_ns = unsafe { send_ptr(main_bundle, c"bundlePath") };
                if let Some(path) = unsafe { ns_string_to_rust(path_ns) } {
                    let pb = PathBuf::from(path);
                    if pb.extension().and_then(|e| e.to_str()) == Some("app") {
                        return Some(fs::canonicalize(&pb).unwrap_or(pb));
                    }
                }
            }
        }
        let exe = std::env::current_exe().ok()?;
        let macos_dir = exe.parent()?;
        if macos_dir.file_name().and_then(|n| n.to_str()) != Some("MacOS") {
            return None;
        }
        let contents = macos_dir.parent()?;
        let app_dir = contents.parent()?;
        (app_dir.extension().and_then(|e| e.to_str()) == Some("app"))
            .then(|| fs::canonicalize(app_dir).unwrap_or_else(|_| app_dir.to_path_buf()))
    }

    fn is_suppressed() -> bool {
        let defaults_cls = cls(c"NSUserDefaults");
        if defaults_cls.is_null() {
            return false;
        }
        let defaults = unsafe { send_ptr(defaults_cls, c"standardUserDefaults") };
        let Some(key) = CfStr::new(SUPPRESS_KEY) else {
            return false;
        };
        !defaults.is_null()
            && unsafe { msg_i8_ptr(defaults, sel(c"boolForKey:"), key.as_ptr()) != 0 }
    }

    fn set_suppressed() {
        let defaults_cls = cls(c"NSUserDefaults");
        if defaults_cls.is_null() {
            return;
        }
        let defaults = unsafe { send_ptr(defaults_cls, c"standardUserDefaults") };
        let Some(key) = CfStr::new(SUPPRESS_KEY) else {
            return;
        };
        if !defaults.is_null() {
            unsafe {
                msg_void_i8_ptr(defaults, sel(c"setBool:forKey:"), 1, key.as_ptr());
                send_void(defaults, c"synchronize");
            }
        }
    }

    fn resolve_original_translocated_path(bundle_path: &Path) -> Option<PathBuf> {
        let path_str = bundle_path.to_string_lossy();
        if !path_str.contains("/AppTranslocation/") {
            return None;
        }
        let handle = unsafe {
            dlopen(
                c"/System/Library/Frameworks/Security.framework/Security".as_ptr(),
                RTLD_LAZY,
            )
        };
        if handle.is_null() {
            return None;
        }
        let sym = unsafe { dlsym(handle, c"SecTranslocateCreateOriginalPathForURL".as_ptr()) };
        if sym.is_null() {
            return None;
        }
        type TranslocateFn =
            unsafe extern "C" fn(*const c_void, *mut *const c_void) -> *const c_void;
        let resolve: TranslocateFn = unsafe { std::mem::transmute(sym) };
        let url_cls = cls(c"NSURL");
        let path_cf = CfStr::new(&path_str)?;
        let ns_url = unsafe { send_ptr_ptr(url_cls, c"fileURLWithPath:", path_cf.as_ptr()) };
        if ns_url.is_null() {
            return None;
        }
        let mut cf_err: *const c_void = ptr::null();
        let orig_url = CfRef::new(unsafe { resolve(ns_url.cast_const(), &mut cf_err) })?;
        if !cf_err.is_null() {
            drop(CfRef::new(cf_err));
        }
        let orig_path = unsafe { send_ptr(orig_url.as_ptr().cast_mut(), c"path") };
        unsafe { ns_string_to_rust(orig_path) }.map(PathBuf::from)
    }

    fn is_dir_writable(dir: &Path) -> bool {
        let fm_cls = cls(c"NSFileManager");
        if fm_cls.is_null() {
            return false;
        }
        let fm = unsafe { send_ptr(fm_cls, c"defaultManager") };
        let Some(path_cf) = CfStr::new(&dir.to_string_lossy()) else {
            return false;
        };
        !fm.is_null()
            && unsafe { msg_i8_ptr(fm, sel(c"isWritableFileAtPath:"), path_cf.as_ptr()) != 0 }
    }

    pub fn copy_bundle(source: &Path, candidate: &Path) -> Result<(), String> {
        match Command::new("/usr/bin/ditto")
            .args([source, candidate])
            .output()
        {
            Ok(out) if out.status.success() => Ok(()),
            _ => Err("Couldn’t copy Cloak. Check free space and try again.".into()),
        }
    }

    fn install_copy(source: &Path, home: &Path, is_dev: bool) -> Result<(), String> {
        let applications = Path::new("/Applications");
        let target = if is_dev || !is_dir_writable(applications) {
            let dir = home.join("Applications");
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            dir
        } else {
            applications.to_owned()
        };
        let name = if is_dev {
            source
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| s.starts_with("Cloak Dev ") && s.ends_with(".app"))
                .ok_or("Invalid development bundle name.")?
        } else {
            "Cloak.app"
        };
        let destination = target.join(name);
        let stage = tempfile::Builder::new()
            .prefix(".cloak-install-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(&target)
            .map_err(|e| e.to_string())?;
        let candidate = stage.path().join(name);
        copy_bundle(source, &candidate)?;

        // Updates and first installs use the same signing requirement. Preserve Gatekeeper metadata.
        if !is_dev {
            super::verify_signature(&candidate, None)?;
        }
        let flags = if destination.try_exists().map_err(|e| e.to_string())? {
            if is_dev || destination.is_symlink() {
                return Err("An app with this name is already installed.".into());
            }
            super::verify_signature(&destination, None)?;
            RenameFlags::EXCHANGE
        } else {
            RenameFlags::NOREPLACE
        };
        let origin = Some((source, is_dev));
        install_staged(stage, &candidate, &destination, flags, origin)
    }

    /// Install a verified copy and queue its launch after the old process releases the profile.
    pub fn install_staged(
        stage: tempfile::TempDir,
        candidate: &Path,
        destination: &Path,
        flags: RenameFlags,
        moved_from: Option<(&Path, bool)>,
    ) -> Result<(), String> {
        let reopen = match moved_from {
            Some((_, true)) => r#""$1/Contents/MacOS/cloak-desktop" &"#,
            Some((_, false)) => r#"/usr/bin/open "$1" || exit 1"#,
            None => r#"exec "$@" || exit 1"#,
        };
        let script = format!(
            r#"while kill -0 "$0" 2>/dev/null; do /bin/sleep 0.1; done
               {reopen}
               if [ -n "$2" ]; then /usr/bin/hdiutil detach "$2" -quiet; fi"#
        );
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", &script, &std::process::id().to_string()]);
        if let Some((source, _)) = moved_from {
            cmd.current_dir("/").arg(destination);
            let original = resolve_original_translocated_path(source);
            cmd.args(
                mounted_cloak_volume_for(source)
                    .or_else(|| original.as_deref().and_then(mounted_cloak_volume_for)),
            );
        } else {
            // Launch Services can drop the caller's sandbox and arguments. Inherit the
            // environment and working directory, replaying only profile paths.
            cmd.arg(destination.join("Contents/MacOS/cloak-desktop"));
            let args: Vec<_> = std::env::args_os().skip(1).collect();
            for key in ["--db-dir", "--data-dir", "--readonly-host-dir"] {
                if let Some(pair) = args.windows(2).find(|pair| pair[0] == key) {
                    cmd.args(pair);
                }
            }
        }
        cmd.process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        renameat_with(CWD, candidate, CWD, destination, flags)
            .map_err(|_| "macOS couldn’t install Cloak. Check permissions in Applications.")?;
        if cmd.spawn().is_err() {
            if renameat_with(CWD, destination, CWD, candidate, flags).is_err() {
                let _ = stage.keep();
                return Err("Cloak installed. Quit and reopen this copy of Cloak.".into());
            }
            return Err("Cloak couldn’t schedule a restart. Try again.".into());
        }
        Ok(())
    }

    fn show_move_failed_alert() {
        let alert_cls = cls(c"NSAlert");
        if alert_cls.is_null() {
            return;
        }
        let alert = unsafe { alloc_init(alert_cls) };
        if alert.is_null() {
            return;
        }
        unsafe {
            msg_void_isize(alert, sel(c"setAlertStyle:"), NS_ALERT_STYLE_WARNING);
            set_cf_str(
                alert,
                c"setMessageText:",
                "Couldn't move Cloak automatically",
            );
            set_cf_str(
                alert,
                c"setInformativeText:",
                "Drag Cloak.app into your Applications folder in Finder, then open it from there.",
            );
            let _ = send_isize(alert, c"runModal");
            objc_release(alert);
        }
    }

    pub(super) fn prompt_if_needed(is_dev: bool) -> bool {
        let _pool = PoolGuard::push();
        if is_suppressed() {
            return false;
        }
        let (Some(bundle_path), Some(home_dir)) = (current_bundle_path(), user_home_dir()) else {
            return false;
        };
        if !should_prompt_move_to_applications(&bundle_path, &home_dir)
            || (is_dev && mounted_cloak_volume_for(&bundle_path).is_none())
        {
            return false;
        }

        let app_cls = cls(c"NSApplication");
        let alert_cls = cls(c"NSAlert");
        if app_cls.is_null() || alert_cls.is_null() {
            return false;
        }
        let ns_app = unsafe { send_ptr(app_cls, c"sharedApplication") };
        if !ns_app.is_null() {
            unsafe {
                let _ = msg_i8_isize(
                    ns_app,
                    sel(c"setActivationPolicy:"),
                    NS_APPLICATION_ACTIVATION_POLICY_REGULAR,
                );
                msg_void_i8(ns_app, sel(c"activateIgnoringOtherApps:"), 1);
            }
        }

        let alert = unsafe { alloc_init(alert_cls) };
        if alert.is_null() {
            return false;
        }
        let (response, suppressed) = unsafe {
            msg_void_isize(alert, sel(c"setAlertStyle:"), NS_ALERT_STYLE_INFORMATIONAL);
            set_cf_str(
                alert,
                c"setMessageText:",
                "Move Cloak to your Applications folder?",
            );
            set_cf_str(
                alert,
                c"setInformativeText:",
                "Cloak will reopen from Applications so it can update automatically.",
            );
            if let Some(move_btn) = CfStr::new("Move to Applications") {
                let _ = send_ptr_ptr(alert, c"addButtonWithTitle:", move_btn.as_ptr());
            }
            if let Some(not_now_btn) = CfStr::new("Not Now") {
                let _ = send_ptr_ptr(alert, c"addButtonWithTitle:", not_now_btn.as_ptr());
            }
            send_void_bool(alert, c"setShowsSuppressionButton:", true);
            let supp_btn = send_ptr(alert, c"suppressionButton");
            if !supp_btn.is_null() {
                set_cf_str(supp_btn, c"setTitle:", "Don't ask again");
            }
            let resp = send_isize(alert, c"runModal");
            let checked =
                !supp_btn.is_null() && send_isize(supp_btn, c"state") == NS_CONTROL_STATE_ON;
            objc_release(alert);
            (resp, checked)
        };

        if suppressed {
            set_suppressed();
        }
        if response != NS_ALERT_FIRST_BUTTON_RETURN {
            return false;
        }

        match install_copy(&bundle_path, &home_dir, is_dev) {
            Ok(()) => true,
            Err(err) => {
                eprintln!("cloak-platform: move to Applications failed: {err}");
                show_move_failed_alert();
                false
            }
        }
    }
}
