use std::fs::File;
use std::io::{self, Cursor, Write};

use cpio::NewcBuilder;
use rand::{TryRng, rngs::SysRng};
use serde::Deserialize;
use tempfile::TempDir;
use zeroize::Zeroizing;

use crate::hyperv_guest::HyperVGuestConfig;

/// Give HCS a disposable kernel copy and append the private per-boot files to
/// an initramfs copy, using the same Linux newc layout as CloakHost/BootFiles.swift.
pub(crate) fn prepare(config: &mut HyperVGuestConfig) -> io::Result<TempDir> {
    let dir = tempfile::Builder::new().prefix("cloak-boot-").tempdir()?;
    crate::storage::set_hyperv_boot_directory_permissions(dir.path())?;
    let kernel = dir.path().join("Image");
    let initrd = dir.path().join("initrd.gz");
    // Create both files here so their access rules come from the boot directory.
    io::copy(&mut File::open(&config.kernel_path)?, &mut File::create_new(&kernel)?)?;
    let mut output = File::create_new(&initrd)?;
    let size = io::copy(&mut File::open(&config.initrd_path)?, &mut output)?;
    output.write_all(&[0; 3][..((4 - size % 4) % 4) as usize])?;

    #[derive(Deserialize)]
    struct Release {
        model: String,
    }
    let release: Release = serde_json::from_str(include_str!("../../../../app/release.json"))?;
    let adapter_token = new_boot_secret()?;
    let rewriter_key = new_boot_secret()?;
    let files: [(&str, u32, u32, u32, &[u8]); 5] = [
        (
            "run/cloak/adapter-token",
            0o400,
            1001,
            1001,
            adapter_token.as_bytes(),
        ),
        (
            "run/cloak/rewriter-key",
            0o440,
            0,
            1003,
            rewriter_key.as_bytes(),
        ),
        ("etc/cloak/model", 0o444, 0, 0, release.model.as_bytes()),
        // The Windows boot check reads the sender greeting without issuing model requests.
        ("etc/cloak/cases.jsonl", 0o444, 0, 0, b""),
        ("etc/cloak/serve", 0o444, 0, 0, b""),
    ];
    let entries = files.into_iter().map(|(name, mode, uid, gid, bytes)| {
        (
            NewcBuilder::new(name)
                .mode(0o100000 | mode)
                .uid(uid)
                .gid(gid),
            Cursor::new(bytes),
        )
    });
    cpio::write_cpio(entries, output)?.sync_all()?;
    config.kernel_path = kernel;
    config.initrd_path = initrd;
    Ok(dir)
}

fn new_boot_secret() -> io::Result<Zeroizing<String>> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    SysRng
        .try_fill_bytes(&mut *bytes)
        .map_err(io::Error::other)?;
    Ok(Zeroizing::new(hex::encode(bytes.as_slice())))
}
