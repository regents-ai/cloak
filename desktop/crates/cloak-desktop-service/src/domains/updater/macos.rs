//! Prepare a complete, signed replacement off the UI thread. Only swap bundles after
//! the normal save-before-quit pass, while the original update is still selected.
use super::{InstallAction, VerifiedUpdate, is_newer_release};
use cloak_core::storage::reject_symlink_path;
use cloak_core::trust_bundle::sha256_file_hex;
use cloak_platform::macos::MACOS_BUNDLE_ID_PROD;
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Stdio};

const EXECUTABLE: &str = "Contents/MacOS/cloak-desktop";

fn run(cmd: &mut Command, failure: &str) -> Result<(), String> {
    match cmd.stdin(Stdio::null()).output() {
        Ok(out) if out.status.success() => Ok(()),
        _ => Err(failure.into()),
    }
}

fn plist(bundle: &Path, key: &str) -> Result<String, String> {
    Command::new("/usr/bin/plutil")
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(bundle.join("Contents/Info.plist"))
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_owned())
        .ok_or_else(|| "Couldn’t read Cloak’s app version.".into())
}

fn verify_signature(app: &Path, cdhash: Option<&str>) -> Result<(), String> {
    let mut requirement = format!(
        "anchor apple generic and identifier \"{MACOS_BUNDLE_ID_PROD}\" and certificate leaf[subject.OU] = \"367G3Z7G3J\" \
         and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"
    );
    if let Some(hash) = cdhash {
        requirement.push_str(&format!(" and cdhash H\"{hash}\""));
    }
    run(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(format!("-R={requirement}"))
            .arg(app),
        "Cloak’s app signature doesn’t match the release.",
    )
}

pub(super) fn prepare(update: &VerifiedUpdate, exe: &Path) -> Result<InstallAction, String> {
    let target = exe
        .ancestors()
        .nth(3)
        .filter(|app| app.extension().is_some_and(|s| s == "app") && exe.ends_with(EXECUTABLE))
        .ok_or("Run Cloak from the installed app to update it.")?
        .to_owned();
    reject_symlink_path(&target).map_err(|_| "Open the installed copy of Cloak to update it.")?;
    let original = fs::metadata(&target).map_err(|_| "The installed app is unavailable.")?;
    verify_signature(&target, None)?;
    let release = &update.release;
    let build = release
        .build
        .as_deref()
        .ok_or("The update has no build number.")?;
    if !is_newer_release(
        &plist(&target, "CFBundleShortVersionString")?,
        &plist(&target, "CFBundleVersion")?,
        &release.version,
        Some(build),
    ) {
        return Err("Cloak has changed. Check for updates again.".into());
    }

    // Both hashes are included in the same signed SHA256SUMS.txt as the disk image.
    let sums = update
        .signed_sums
        .as_deref()
        .ok_or("Missing signed release checksums.")?;
    let field = |key: &str, len| {
        sums.lines()
            .find_map(|line| line.strip_prefix(key))
            .and_then(|s| s.split_whitespace().next())
            .filter(|s| s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or("Missing signed app checksum.")
    };
    let binary_hash = field("# Installed App Binary SHA-256:", 64)?;
    let cdhash = field("# App Code Directory Hash (CDHash):", 40)?;

    let stage = tempfile::Builder::new()
        .prefix(".cloak-update-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(target.parent().ok_or("Missing app folder.")?)
        .map_err(|_| "Cloak can’t write to its app folder. Check permissions and free space.")?;
    let mount = stage.path().join("volume");
    let candidate = stage.path().join("Cloak.app");
    let image = stage.path().join("update.dmg");
    update.copy_verified(&image)?;
    run(
        Command::new("/usr/bin/hdiutil")
            .args([
                "attach",
                "-readonly",
                "-nobrowse",
                "-noautoopen",
                "-mountpoint",
            ])
            .arg(&mount)
            .arg(&image),
        "Couldn’t read the update disk image.",
    )?;
    let copied = run(
        Command::new("/usr/bin/ditto")
            .arg(mount.join("Cloak.app"))
            .arg(&candidate),
        "Couldn’t copy the update. Check free space and try again.",
    );
    run(
        Command::new("/usr/bin/hdiutil").arg("detach").arg(&mount),
        "Couldn’t unmount the update disk image. Try again.",
    )?;
    copied?;
    let binary = candidate.join(EXECUTABLE);
    reject_symlink_path(&binary).map_err(|_| "Unexpected app executable path.")?;
    if plist(&candidate, "CFBundleShortVersionString")? != release.version
        || plist(&candidate, "CFBundleVersion")? != build
        || plist(&candidate, "CFBundleExecutable")? != "cloak-desktop"
        || sha256_file_hex(&binary).as_deref().ok() != Some(binary_hash)
    {
        return Err("The copied app doesn’t match the signed update.".into());
    }
    verify_signature(&candidate, Some(cdhash))?;

    Ok(InstallAction::Restart(Box::new(move || {
        let current =
            fs::symlink_metadata(&target).map_err(|_| "Cloak moved during the update.")?;
        if (current.dev(), current.ino()) != (original.dev(), original.ino()) {
            return Err("Cloak changed during the update. Check for updates again.".into());
        }
        // One filesystem operation. Failure leaves the installed app in place.
        renameat_with(CWD, &candidate, CWD, &target, RenameFlags::EXCHANGE)
            .map_err(|_| "macOS couldn’t replace Cloak. Check permissions in Applications.")?;
        drop(stage);
        Ok(target)
    })))
}
